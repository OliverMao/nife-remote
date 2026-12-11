//! 被控端的入站防火墙规则。
//!
//! 为什么需要：同一内网的两台设备本来可以直接连（`nife_remote_link::direct`：控制端往被控端的
//! 局域网地址发 QUIC 握手，不经过中转）。但 Windows 防火墙默认**拦入站**，而连接中转是出站、
//! 一向放行——于是"能连上中转、直连永远打不通"，画面一直绕中转走，延迟和带宽都吃亏。
//!
//! 规则只放行三样东西，能窄就窄：
//!
//! * **只这个程序**（`program=` 指向 nife-remote.exe），不是开端口给所有程序；
//! * **只有 UDP**（直连是 QUIC/UDP；中转、文件传输、端口转发都是本机主动出去的，不需要入站）；
//! * **只有专用网络和域网络**（`profile=private,domain`）。公共网络（咖啡厅、机场、酒店）
//!   不接受入站——那种地方本来也不该有同账号的设备直连你。
//!
//! 装不装得上取决于有没有管理员权限：安装包（NSIS）以管理员身份跑 `--install`，所以正常安装
//! 都会装上。手工解压、绿色版没有这一步，直连就用不了（照常走中转），所以装不上只警告、
//! 不让安装失败。

use std::path::Path;
use std::process::Command;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

use anyhow::{Context, Result};
use tracing::{info, warn};

/// 规则名：固定一个，重装时先删旧的再加，不会越装越多
const RULE_NAME: &str = "Nife Remote";

/// `CREATE_NO_WINDOW`：安装包调用时不要弹一个黑框
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 装上（或更新）入站规则。失败返回错误，调用方按"直连可能用不了"处理
pub fn ensure(exe: &Path) -> Result<()> {
    // 先删同名规则：升级时程序路径变了，留着旧的会指向一个已经不存在的文件
    let _ = netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={RULE_NAME}"),
    ]);
    let program = exe.display().to_string();
    netsh(&[
        "advfirewall",
        "firewall",
        "add",
        "rule",
        &format!("name={RULE_NAME}"),
        "dir=in",
        "action=allow",
        "protocol=UDP",
        &format!("program={program}"),
        "profile=private,domain",
        "enable=yes",
        "description=Nife Remote direct connection (LAN, no relay)",
    ])?;
    info!(%program, "the inbound firewall rule for direct connections is in place");
    Ok(())
}

/// 卸载：把规则删掉（留着一条指向已经不存在的程序的规则没有意义）
pub fn remove() {
    match netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={RULE_NAME}"),
    ]) {
        Ok(_) => info!("the inbound firewall rule is removed"),
        Err(e) => warn!("can't remove the inbound firewall rule: {e:#}"),
    }
}

/// 跑一条 netsh：返回标准输出 + 标准错误（失败时 netsh 把原因写在这两处）
fn netsh(args: &[&str]) -> Result<String> {
    let netsh = netsh_path();
    let mut command = Command::new(&netsh);
    command.args(args);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let out = command
        .output()
        .with_context(|| format!("running {netsh:?}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        return Ok(text);
    }
    anyhow::bail!("{netsh:?} {} failed: {}", args.join(" "), text.trim())
}

/// `netsh` 在 System32 里；`SystemRoot` 读不到就按 PATH 找
fn netsh_path() -> String {
    std::env::var("SystemRoot")
        .map(|root| format!(r"{root}\System32\netsh.exe"))
        .unwrap_or_else(|_| "netsh".to_string())
}
