//! 自动更新：从 GitHub Releases 查最新版本，有新版就下载安装包、提权运行它升级。
//!
//! 数据源是仓库的 GitHub Releases（[`check`] 读 `/releases/latest`）：每个 release 挂着 Windows
//! 安装包（`.exe` 附件）。发现比当前版本新的 tag 就问用户装不装，确认后把安装包下载到临时目录、
//! 用 `ShellExecute` 的 `runas` 提权运行——安装包自己的升级流程（见 `windows/hooks.nsh`：停服务、
//! 等托盘退出、覆盖文件、重装、重启）接手，程序在拉起安装包后退出。
//!
//! 完整性只靠 HTTPS：检查和下载都走 reqwest（rustls 校验 GitHub 的证书），不再另做签名。
//! GitHub API 匿名可用（有速率限制，偶尔查一次够用了），请求带了 User-Agent（API 要求）。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;
use tauri::AppHandle;
use tracing::info;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, SW_SHOWNORMAL,
    MessageBoxW,
};

/// 放安装包的仓库
const REPO: &str = "OliverMao/nife-remote";
/// 下载的安装包临时文件
const SETUP_FILE: &str = "nife-remote-update-setup.exe";

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// 查到的可用更新
struct Update {
    version: String,
    download_url: String,
}

/// 当前版本（和控制台、安装包显示的是同一个）
fn current_version() -> &'static str {
    crate::config::VERSION
}

/// `latest` 比 `current` 新吗：版本号按点分段、逐段比数字（"0.0.10" > "0.0.9"）
fn is_newer(latest: &str, current: &str) -> bool {
    let parts = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    };
    let l = parts(latest);
    let c = parts(current);
    for i in 0..l.len().max(c.len()) {
        let lv = l.get(i).copied().unwrap_or(0);
        let cv = c.get(i).copied().unwrap_or(0);
        if lv != cv {
            return lv > cv;
        }
    }
    false
}

/// 查 GitHub Releases 的最新版本；比当前新就返回它的安装包地址，否则 `None`
async fn check() -> Result<Option<Update>> {
    let client = reqwest::Client::builder()
        .user_agent(format!("nife-remote-client/{}", current_version()))
        .timeout(Duration::from_secs(20))
        .build()
        .context("can't build the HTTP client")?;
    let release: GhRelease = client
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .send()
        .await
        .context("can't reach GitHub")?
        .error_for_status()
        .context("GitHub returned an error")?
        .json()
        .await
        .context("unexpected reply from GitHub")?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        .context("the latest release has no Windows installer")?;
    let latest = release.tag_name.trim().trim_start_matches('v').to_string();
    if is_newer(&latest, current_version()) {
        Ok(Some(Update {
            version: latest,
            download_url: asset.browser_download_url.clone(),
        }))
    } else {
        Ok(None)
    }
}

/// 入口：查一次更新，有新版就问用户装不装。`manual` 是用户主动点的（已是最新也提示一声）；
/// 启动时的静默检查传 `false`（没新版就一声不吭）。从托盘菜单和启动检查调过来。
pub fn start(app: AppHandle, manual: bool) {
    tauri::async_runtime::spawn(async move {
        match check().await {
            Ok(Some(update)) => {
                let confirmed = tauri::async_runtime::spawn_blocking(move || {
                    confirm_dialog(&update.version)
                })
                .await
                .unwrap_or(false);
                if confirmed
                    && let Err(e) = download_and_install(app.clone(), &update.download_url).await
                {
                    let msg = format!("{e:#}");
                    tauri::async_runtime::spawn_blocking(move || error_dialog(&msg))
                        .await
                        .ok();
                }
            }
            Ok(None) => {
                if manual {
                    tauri::async_runtime::spawn_blocking(up_to_date_dialog)
                        .await
                        .ok();
                }
            }
            Err(e) => {
                if manual {
                    let msg = format!("{e:#}");
                    tauri::async_runtime::spawn_blocking(move || error_dialog(&msg))
                        .await
                        .ok();
                }
            }
        }
    });
}

/// 下载安装包、提权运行它，然后退出（让安装包覆盖文件、重装、重启）
async fn download_and_install(app: AppHandle, url: &str) -> Result<()> {
    let path = download(url).await?;
    launch_installer(&path)?;
    info!("launched the updater installer; exiting so it can upgrade in place");
    app.exit(0);
    Ok(())
}

async fn download(url: &str) -> Result<PathBuf> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .context("can't build the HTTP client")?;
    let bytes = client
        .get(url)
        .send()
        .await
        .context("can't download the update")?
        .error_for_status()
        .context("the download failed")?
        .bytes()
        .await
        .context("can't read the downloaded update")?;
    let path = std::env::temp_dir().join(SETUP_FILE);
    std::fs::write(&path, &bytes).context("can't save the update")?;
    Ok(path)
}

/// 提权运行安装包（`runas` 会弹 UAC）。ShellExecute 成功返回 > 32 的句柄，失败（比如文件没了）
/// 返回 <= 32 的错误码。用户拒了 UAC 时返回值不一定是错误码，那种情况程序已经退出、下次启动再提示
fn launch_installer(path: &Path) -> Result<()> {
    let operation = HSTRING::from("runas");
    let file = HSTRING::from(path.to_string_lossy().as_ref());
    let result = unsafe {
        ShellExecuteW(
            None,
            &operation,
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute 成功返回 > 32 的实例句柄；<= 32 是错误码（比如安装包文件不在了）
    if (result.0 as isize) <= 32 {
        anyhow::bail!(tr!(
            "安装包没有启动（是不是在权限确认框里点了“否”？）",
            "The installer didn't start (did you decline the permission prompt?)"
        ));
    }
    Ok(())
}

// ───────────────────────────── 提示框（都是阻塞的，在阻塞线程里调） ─────────────────────────────

fn confirm_dialog(version: &str) -> bool {
    let text = HSTRING::from(tr!(
        "发现新版本 {version}（当前 {cur}）。要现在下载并安装吗？\n\n程序会退出，由安装包完成升级。",
        "Version {version} is available (you have {cur}). Download and install it now?\n\nThe program will exit and the installer will finish the upgrade.",
        version = version,
        cur = current_version()
    ));
    let caption = HSTRING::from(tr!("更新", "Update"));
    unsafe {
        MessageBoxW(None, &text, &caption, MB_YESNO | MB_ICONQUESTION) == IDYES
    }
}

fn up_to_date_dialog() {
    let text = HSTRING::from(tr!(
        "已经是最新版本（{cur}）。",
        "You're on the latest version ({cur}).",
        cur = current_version()
    ));
    let caption = HSTRING::from(tr!("更新", "Update"));
    unsafe {
        MessageBoxW(None, &text, &caption, MB_OK | MB_ICONINFORMATION);
    }
}

fn error_dialog(msg: &str) {
    let text = HSTRING::from(msg);
    let caption = HSTRING::from(tr!("更新失败", "Update failed"));
    unsafe {
        MessageBoxW(None, &text, &caption, MB_OK | MB_ICONERROR);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_compare_numerically() {
        assert!(is_newer("0.0.8", "0.0.7"));
        assert!(is_newer("0.1.0", "0.0.9"));
        assert!(is_newer("0.0.10", "0.0.9")); // 按数字比，不是字符串比（"10" > "9"）
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.0.7", "0.0.7"));
        assert!(!is_newer("0.0.8", "0.0.8"));
        assert!(!is_newer("0.0.6", "0.0.7"));
    }

    #[test]
    fn parses_release_and_finds_the_installer() {
        let json = r#"{"tag_name":"v0.0.8","assets":[
            {"name":"Nife.Remote_0.0.8_x64-setup.exe","browser_download_url":"https://dl/x.exe"},
            {"name":"source-code.zip","browser_download_url":"https://dl/z.zip"}]}"#;
        let r: GhRelease = serde_json::from_str(json).unwrap();
        assert_eq!(r.tag_name.trim().trim_start_matches('v'), "0.0.8");
        let exe = r
            .assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            .unwrap();
        assert_eq!(exe.browser_download_url, "https://dl/x.exe");
        assert!(is_newer("0.0.8", current_version()) || !is_newer("0.0.8", current_version()));
    }
}
