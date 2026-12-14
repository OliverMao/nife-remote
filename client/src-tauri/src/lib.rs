//! Nife Remote 客户端：同一个二进制既是被控端也是控制端。
//!
//! * 启动后默认是**被控端**：只有托盘图标，没有任何窗口；
//! * 托盘菜单可切换为**控制端**：打开现代化控制台，可同时控制多台电脑；
//! * Windows 需要安装：被控端作为系统服务运行（见 `winsvc`），托盘只负责显示和操作；
//!   调试构建直接运行时被控端在本进程里运行；
//! * 配置和数据只有一个 `config.toml`（见 [`config`]）：服务器设置、本机的控制码、控制台的"我的设备"
//!   （见 [`devices`]），在安装目录里；被删掉了会自动重新生成。其余运行时产生的文件退出时删除（见 [`ephemeral`]）；
//! * 界面支持中文 / 英文，默认跟随系统语言（见 [`i18n`]）。

// 最先声明：其它模块都要用到 `tr!`
#[macro_use]
mod i18n;
mod accounts;
mod clipboard;
mod config;
mod console;
mod devices;

mod ephemeral;
mod fullscreen;
pub mod host;
mod peer;
mod ports;
mod presence;
mod profile;
mod relay;
mod single_instance;
pub mod status;
mod sysinfo;
mod tray;
mod update;
mod viewer;
mod winsvc;

use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, Weak};
use std::time::Duration;

use nife_remote_link::controller::ControllerService;
use nife_remote_link::secure::Identity;
use nife_remote_link::{Problem, ServerState};
use serde::Serialize;
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tracing::{info, warn};

use host::{HostCmd, HostService};
use i18n::Lang;
use status::{HostStatus, StatusHub};

const CONSOLE: &str = "main";

pub struct AppState {
    hub: StatusHub,
    services: Mutex<Services>,
    webview_dirs: Mutex<Vec<PathBuf>>,
    /// Windows 安装版：被控端在系统服务里运行（托盘只负责显示和操作），切换模式不影响它
    service_mode: bool,
    /// 控制台连过来的 WebSocket 地址（第一次要的时候开始监听，见 [`console`]）
    console: tokio::sync::OnceCell<String>,
    /// 开着的远程窗口（控制台左栏"会话中"，见 [`viewer`]）
    open: viewer::Open,
    /// 每条控制台连接的控制端服务（弱引用，见 [`console`] 的 `on_service`）：
    /// 界面的"重试"用它们立即重连一次中转服务器（见 [`controller_retry`]）
    console_svcs: Mutex<Vec<Weak<ControllerService>>>,
}

#[derive(Default)]
struct Services {
    host: Option<Hosting>,
    /// 控制端模式：控制台的身份（端到端加密）。控制端服务每个控制台连接一个，在 [`console`] 里
    controller: Option<Identity>,
}

/// 被控端在哪里运行
enum Hosting {
    /// 本进程里
    InProcess(HostService),
    /// Windows 安装版：系统服务里，托盘经命名管道和它通信
    Service(winsvc::ipc::AgentLink),
}

/// 托盘菜单里对配对的操作
#[derive(Debug, Clone)]
enum PairingCmd {
    /// 换一个配对码（暂停了的配对随之恢复）。托盘菜单精简成两项后暂时没有入口，
    /// 留着给以后放回界面用（控制台里改的是具体某个码，见 [`PairingCmd::Set`]）
    #[allow(dead_code)]
    NewCode,
    /// 换成本机用户填的配对码
    Set(String),
    /// 忘掉所有配对过的控制端（下次要重新输配对码）。同上：暂时没有界面入口
    #[allow(dead_code)]
    Forget,
}

impl Hosting {
    fn send(&self, cmd: HostCmd) {
        match self {
            Hosting::InProcess(h) => h.send(cmd),
            Hosting::Service(link) => link.send(match cmd {
                HostCmd::KickAll => winsvc::ipc::ToAgent::KickAll,
                HostCmd::Kick { session_id } => winsvc::ipc::ToAgent::Kick { session_id },
                HostCmd::NewCode => winsvc::ipc::ToAgent::NewCode,
            }),
        }
    }

    /// 登录同一个账号的其它设备的控制台公钥：这些控制端不用输配对码。
    /// 本进程里的被控端直接改，Windows 安装版经命名管道交给服务里的被控端
    fn trust(&self, keys: Vec<String>) {
        match self {
            Hosting::InProcess(h) => {
                let gate = h.gate().clone();
                std::thread::spawn(move || gate.set_trusted_controllers(keys));
            }
            Hosting::Service(link) => link.send(winsvc::ipc::ToAgent::TrustControllers { keys }),
        }
    }

    /// 界面上改了"验证方式 / 允许他人远程协助"：本进程里的被控端直接改，服务里的经管道通知
    fn access(&self, verify: profile::Verify, allow: bool) {
        match self {
            Hosting::InProcess(h) => {
                let gate = h.gate().clone();
                std::thread::spawn(move || {
                    gate.set_access(crate::host::gate::access_from_verify(verify));
                    gate.set_allowed(allow);
                });
            }
            Hosting::Service(link) => link.send(winsvc::ipc::ToAgent::SetAccess {
                verify: verify.as_str().to_string(),
                allow,
            }),
        }
    }

    fn pairing(&self, cmd: PairingCmd) {
        match self {
            Hosting::InProcess(h) => {
                let gate = h.gate().clone();
                // 要写配置文件，不在主线程上做
                std::thread::spawn(move || match cmd {
                    PairingCmd::NewCode => gate.new_pairing_code(),
                    PairingCmd::Set(code) => gate.set_pairing_code(&code),
                    PairingCmd::Forget => gate.forget_paired(),
                });
            }
            Hosting::Service(link) => link.send(match cmd {
                PairingCmd::NewCode => winsvc::ipc::ToAgent::NewPairingCode,
                PairingCmd::Set(code) => winsvc::ipc::ToAgent::SetPairingCode { code },
                PairingCmd::Forget => winsvc::ipc::ToAgent::ForgetPaired,
            }),
        }
    }
}

// ───────────────────────────── 后台服务 ─────────────────────────────

/// 启动被控端和控制端（不涉及窗口）。两者同时在跑：被控端让别人连本机，控制端让控制台去连别人。
/// 被控端在系统服务里运行时（Windows 安装版）只准备控制台的身份。
fn start_services(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut sv = state.services.lock().unwrap();
    if sv.host.is_none() {
        hub_reset_host(state.hub.clone(), state.service_mode);
        sv.host = Some(if state.service_mode {
            start_service_link(app, &state.hub)
        } else {
            // 被控端在本进程里：启动就开，关窗口不影响
            Hosting::InProcess(HostService::start(state.hub.clone()))
        });
    }
    // 控制台的身份（端到端加密）：第一次用时生成，记进 config.toml。
    // 控制端服务在控制台连上来时启动（见 console）
    if sv.controller.is_none() {
        let (identity, new_key) = config::controller_identity();
        if let Some(key) = new_key {
            save_controller_key(&sv, key);
        }
        sv.controller = Some(identity);
    }
}

/// 被控端另开头时（Windows 安装版：服务里的那个不归我们管）把它的状态清干净
fn hub_reset_host(hub: StatusHub, service_mode: bool) {
    hub.send_modify(|s| {
        s.host = HostStatus::default();
        s.controller = ServerState::Connecting;
        if !service_mode {
            s.service = None;
        }
    });
}

/// 记下控制台新生成的身份。Windows 安装版：配置文件由服务里的被控端维护，经命名管道交给它写
fn save_controller_key(sv: &Services, key: String) {
    if let Some(Hosting::Service(link)) = &sv.host {
        link.send(winsvc::ipc::ToAgent::SaveControllerKey { key });
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = config::save_controller_key(&key) {
            warn!("can't save the console's identity: {e:#}");
        }
    });
}

fn open_console(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(CONSOLE) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let app = app.clone();
    // Windows 上在主线程同步创建 WebView2 可能死锁，放到异步任务中创建
    tauri::async_runtime::spawn(async move {
        let builder =
            WebviewWindowBuilder::new(&app, CONSOLE, WebviewUrl::App("index.html".into()));
        // WebView2 需要一个数据目录（放在临时目录里，用完删除，见 ephemeral）
        let builder = {
            let dir = ephemeral::new_dir();
            app.state::<AppState>()
                .webview_dirs
                .lock()
                .unwrap()
                .push(dir.clone());
            builder.data_directory(dir)
        };
        let builder = builder
            .title(console_title())
            // 首屏就用当前语言（之后的切换通过 lang-changed 事件通知）
            .initialization_script(format!(
                "window.__NIFE_REMOTE_LANG__ = {:?};",
                i18n::current().code()
            ))
            .inner_size(1360.0, 860.0)
            .min_inner_size(820.0, 560.0)
            .center()
            .incognito(true)
            .disable_drag_drop_handler()
            .background_color(tauri::window::Color(9, 11, 16, 255))
            .theme(Some(tauri::Theme::Dark));
        // 无边框：标题栏就是控制台顶部的标签栏（拖动、双击最大化、窗口按钮都由界面处理）
        let builder = builder.decorations(false);
        let built = builder.build();
        match built {
            Ok(w) => {
                let _ = w.set_focus();
            }
            Err(e) => warn!("can't open the console: {e}"),
        }
    });
}

fn console_title() -> String {
    tr!("Nife Remote 控制台", "Nife Remote Console")
}

/// 切换界面语言（托盘菜单或控制台）。
fn set_lang(app: &AppHandle, lang: Lang) {
    if i18n::set(lang) {
        info!(?lang, "switching UI language");
    }
    // 总是通知状态循环刷新托盘菜单：勾选项被点击时系统会自动翻转勾选状态，需要重建菜单恢复
    app.state::<AppState>().hub.send_modify(|_| {});
}

fn on_console_destroyed(app: &AppHandle) {
    // 控制台窗口没了（托盘退出 / 程序退出）：清掉这次运行留下的 WebView 数据目录
    let dirs: Vec<PathBuf> =
        std::mem::take(&mut *app.state::<AppState>().webview_dirs.lock().unwrap());
    for d in dirs {
        ephemeral::remove_in_background(d);
    }
}

pub(crate) fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "console" => open_console(app),
        // 查更新（见 update）：有新版就问装不装
        "check_update" => update::start(app.clone(), true),
        // 其余操作都在主界面里（见 tray::build_menu）
        "quit" => {
            let state = app.state::<AppState>();
            // Windows 安装版：退出 = 被控端也停止（和直接运行时一样，退出后本机不能再被控制）
            if state.service_mode
                && let Err(e) = winsvc::stop()
            {
                warn!("can't stop the Nife Remote service: {e:#}");
            }
            let mut sv = state.services.lock().unwrap();
            sv.host = None;
            sv.controller = None;
            drop(sv);
            app.exit(0);
        }
        _ => {}
    }
}

pub(crate) fn on_tray_left_click(app: &AppHandle) {
    open_console(app);
}

// ───────────────────────────── 前端命令 ─────────────────────────────

/// 控制台的 `appInfo`（经 WebSocket，见 [`console`]）
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: &'static str,
    server: String,
    /// 这个版本能不能登录（账号服务地址是打包时写死的；没有就只提示一句，不露出任何地址）
    account_ready: bool,
    /// 配置过中转服务器没有（没有的话 `server` 只是占位的 127.0.0.1:4433，不连接也不重试）
    configured: bool,
    hostname: String,
    lang: Lang,
    /// 配置文件（也保存着我的设备）的路径，控制台的菜单里显示
    config_path: Option<String>,
}

fn app_info() -> AppInfo {
    AppInfo {
        version: config::VERSION,
        // 账号服务刚分的（内存值）优先，见 config::relay_now
        server: config::relay_now().0,
        account_ready: !accounts::base_url().is_empty(),
        configured: config::configured(),
        hostname: sysinfo::host_identity().0,
        lang: i18n::current(),
        config_path: config::path().map(|p| p.display().to_string()),
    }
}

/// 我的设备（配置文件里本账户的）
#[tauri::command]
async fn devices_load() -> Vec<devices::Device> {
    tauri::async_runtime::spawn_blocking(devices::load)
        .await
        .unwrap_or_default()
}

/// 保存我的设备（控制台传来整个列表）
#[tauri::command]
async fn devices_save(
    state: tauri::State<'_, AppState>,
    devices: Vec<devices::Device>,
) -> Result<(), Problem> {
    let list = tauri::async_runtime::spawn_blocking(move || devices::for_file(devices))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    // Windows 安装版：配置文件在安装目录里，由服务里的被控端维护（托盘没有写权限），经命名管道交给它写
    if state.service_mode {
        let connected = state.hub.borrow().service.is_some_and(|s| s.connected);
        let sv = state.services.lock().unwrap();
        return match &sv.host {
            Some(Hosting::Service(link)) if connected => {
                link.send(winsvc::ipc::ToAgent::SaveDevices { devices: list });
                Ok(())
            }
            _ => Err(Problem::failed(
                "the Nife Remote service isn't reachable from this session",
            )),
        };
    }
    tauri::async_runtime::spawn_blocking(move || config::save_devices(&list))
        .await
        .map_err(Problem::failed)?
        .map_err(|e| Problem::failed(format!("{e:#}")))
}

/// 清理本地缓存：临时文件（WebView 数据目录、上次异常退出的残留），返回删掉的字节数。
/// 控制码、我的设备、登录状态都不动（那些是数据，不是缓存）。
#[tauri::command]
async fn clear_cache() -> Result<u64, Problem> {
    tauri::async_runtime::spawn_blocking(ephemeral::sweep_cache)
        .await
        .map_err(|e| Problem::failed(format!("{e}")))
}

/// 断开某一路控制端（被控中页列表里那一行）
#[tauri::command]
fn kick_session(state: tauri::State<'_, AppState>, session_id: u64) -> Result<(), Problem> {
    let sv = state.services.lock().unwrap();
    let Some(host) = &sv.host else {
        return Err(Problem::failed("the host isn't running"));
    };
    host.send(HostCmd::Kick { session_id });
    Ok(())
}

/// 现在登录的账号（本机记着的登录状态；没登录返回 null）
#[tauri::command]
fn account_get() -> Option<accounts::AccountInfo> {
    accounts::current()
}

/// 打开界面时刷新一下账号信息（凭证过期就变成没登录）
#[tauri::command]
async fn account_refresh() -> Option<accounts::AccountInfo> {
    accounts::refresh().await
}

/// 注册一个账号（注册完直接登录）
#[tauri::command]
async fn account_register(
    name: String,
    password: String,
) -> Result<accounts::AccountInfo, Problem> {
    accounts::register(&name, &password)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 登录
#[tauri::command]
async fn account_login(name: String, password: String) -> Result<accounts::AccountInfo, Problem> {
    accounts::login(&name, &password)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 申请扫码登录的二维码（桌面端拿到 content 自己画）
#[tauri::command]
async fn account_qr_create() -> Result<accounts::QrTicket, Problem> {
    accounts::qr_create()
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 轮询扫码状态；手机确认后这里会把登录凭证存进 session.json
#[tauri::command]
async fn account_qr_poll(ticket: String) -> Result<accounts::QrPoll, Problem> {
    accounts::qr_poll(&ticket)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 取消扫码登录（关掉登录窗口、二维码过期时调用）
#[tauri::command]
async fn account_qr_cancel(ticket: String) -> Result<(), Problem> {
    accounts::qr_cancel(&ticket)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 退出登录
#[tauri::command]
async fn account_logout() -> Result<(), Problem> {
    accounts::logout()
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 改密码（旧密码、新密码）
#[tauri::command]
async fn account_change_password(
    old_password: String,
    new_password: String,
) -> Result<accounts::AccountInfo, Problem> {
    accounts::change_password(&old_password, &new_password)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 账号下的设备列表（"本账号设备"= 登录同一个账号的设备，每台带控制台公钥）
#[tauri::command]
async fn account_devices() -> Result<Vec<accounts::AccountDevice>, Problem> {
    accounts::devices()
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

// ───────────────────────── 本地文件（文件传输窗口左边的这一半） ─────────────────────────

/// 本地打开着的文件（文件传输窗口读发送的文件、写接收的文件）
static LOCAL_FILES: LazyLock<Mutex<host::files::Jobs>> = LazyLock::new(Default::default);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalList {
    path: String,
    parent: Option<String>,
    entries: Vec<host::files::FsEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalData {
    /// base64（文件内容是二进制的，JSON 里这样最省）
    data: String,
    eof: bool,
}

/// 本机能直接跳过去的位置（盘符、桌面、下载……）和默认目录
/// （对象，别用元组：界面上是按 `{places, home}` 读的）
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalRoots {
    places: Vec<host::files::FsPlace>,
    home: String,
}

#[tauri::command]
async fn local_fs_roots() -> LocalRoots {
    let (places, home) = host::files::roots();
    LocalRoots { places, home }
}

/// 列本机的一个目录（`path` 为空 = 默认目录）
#[tauri::command]
async fn local_fs_list(path: String) -> Result<LocalList, String> {
    host::files::list(&path).map(|(path, parent, entries)| LocalList {
        path,
        parent,
        entries,
    })
}

/// 本机的这个文件存不存在（发之前问一次：决定要不要弹"是否替换"）
#[tauri::command]
async fn local_fs_exists(path: String) -> bool {
    host::files::exists(&path)
}

/// 打开本机的一个文件（`write` 为真时清空重写）
#[tauri::command]
async fn local_fs_open(id: u32, path: String, write: bool) -> Result<u64, String> {
    LOCAL_FILES.lock().unwrap().open(id, &path, write)
}

/// 读本机文件的一块
#[tauri::command]
async fn local_fs_read(id: u32, offset: u64, len: u32) -> Result<LocalData, String> {
    let (data, eof) = LOCAL_FILES.lock().unwrap().read(id, offset, len)?;
    Ok(LocalData {
        data: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data),
        eof,
    })
}

/// 写本机文件的一块（`data` 是 base64）
#[tauri::command]
async fn local_fs_write(id: u32, offset: u64, data: String) -> Result<(), String> {
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data.as_bytes())
        .map_err(|e| e.to_string())?;
    LOCAL_FILES.lock().unwrap().write(id, offset, &bytes)
}

/// 关掉本机打开的文件
#[tauri::command]
async fn local_fs_close(id: u32) {
    LOCAL_FILES.lock().unwrap().close(id);
}

// ── 和同账号的另一台设备传文件（经账号服务转发，见 src/peer.rs） ──

/// 开一条到某台设备（控制码）的文件传输隧道，返回隧道号
#[tauri::command]
async fn peer_fs_open(code: String) -> Result<u32, Problem> {
    peer::open(&code, peer::Kind::Files).await.map_err(Problem::failed)
}

/// 往隧道里发一条请求（`data` 原样交给对面）
#[tauri::command]
fn peer_fs_send(tid: u32, data: serde_json::Value) -> Result<(), Problem> {
    peer::send(tid, data).map_err(Problem::failed)
}

/// 关掉隧道
#[tauri::command]
fn peer_fs_close(tid: u32) {
    peer::close(tid);
}

/// 打开一台电脑的**文件传输**窗口（见 src-tauri/src/viewer.rs 的 open_files）
#[tauri::command]
async fn files_open(app: AppHandle, code: String, name: String) -> Result<(), Problem> {
    viewer::open_files(&app, &code, &name)
}

// ── 端口转发（把本机端口接到对方电脑的端口上，见 src/ports.rs） ──

/// 现在这几条规则（状态、连接数、流量）
#[tauri::command]
async fn ports_list() -> Vec<ports::RuleInfo> {
    ports::list()
}

/// 加一条规则并开始转发（`local` 填 0 = 由系统挑一个空闲端口）
#[tauri::command]
async fn ports_add(
    code: String,
    name: String,
    remote: u16,
    local: u16,
) -> Result<ports::RuleInfo, Problem> {
    if remote == 0 {
        return Err(Problem::failed("the remote port can't be 0".to_owned()));
    }
    ports::add(&code, &name, remote, local)
}

/// 重新开始一条规则
#[tauri::command]
async fn ports_start(id: u32) -> Result<(), Problem> {
    ports::start_rule(id).await.map_err(Problem::failed)
}

/// 停掉一条规则（规则留着，可以再开）
#[tauri::command]
async fn ports_stop(id: u32) {
    ports::stop(id);
}

/// 删掉一条规则
#[tauri::command]
async fn ports_remove(id: u32) {
    ports::remove(id);
}

/// 打开一台电脑的**端口转发**窗口（见 src-tauri/src/viewer.rs 的 open_ports）
#[tauri::command]
async fn ports_open(app: AppHandle, code: String, name: String) -> Result<(), Problem> {
    viewer::open_ports(&app, &code, &name)
}

/// 这台设备报到（每 30 秒一次）：账号里的其它设备据此看到它在线
#[tauri::command]
async fn account_heartbeat(code: String) -> Result<(), Problem> {
    accounts::heartbeat(&code)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 把一台设备登记到账号里（只动这一台，返回登记后的完整列表）
#[tauri::command]
async fn account_add_device(code: String, key: String) -> Result<Vec<accounts::AccountDevice>, Problem> {
    accounts::add_device(&code, &key)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 把一台设备从账号里移除（只动这一台，返回移除后的完整列表）
#[tauri::command]
async fn account_remove_device(code: String) -> Result<Vec<accounts::AccountDevice>, Problem> {
    accounts::remove_device(&code)
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))
}

/// 本机的控制台公钥（64 位十六进制，登记到账号里给同账号的其它设备认）。网页版没有
#[tauri::command]
fn controller_public_key() -> String {
    let (identity, _new) = config::controller_identity();
    nife_remote_link::secure::hex(identity.public())
}

/// 登录同一个账号的其它设备的控制台公钥：这些控制端连本机不用输配对码
#[tauri::command]
fn trust_controllers(state: tauri::State<'_, AppState>, keys: Vec<String>) {
    let sv = state.services.lock().unwrap();
    if let Some(host) = &sv.host {
        host.trust(keys);
    }
}

/// 界面自己的偏好和记录（profile.json）：允许协助、验证方式、收藏、最近连接
#[tauri::command]
fn profile_get() -> profile::Profile {
    profile::get()
}

/// 允许他人远程协助：关掉之后正在控的全部断开，也不再接受新的
#[tauri::command]
fn profile_set_allow(
    state: tauri::State<'_, AppState>,
    allow: bool,
) -> Result<profile::Profile, Problem> {
    let (p, ()) = profile::update(|p| {
        let changed = p.allow_assist != allow;
        p.allow_assist = allow;
        (changed, ())
    })
    .map_err(|e| Problem::failed(format!("{e:#}")))?;
    if let Some(host) = &state.services.lock().unwrap().host {
        host.access(p.verify, p.allow_assist);
        if !allow {
            host.send(HostCmd::KickAll);
        }
    }
    Ok(p)
}

/// 验证方式：pairing（配对码）/ approval（本机同意）/ open（不用验证）
#[tauri::command]
fn profile_set_verify(
    state: tauri::State<'_, AppState>,
    verify: String,
) -> Result<profile::Profile, Problem> {
    let verify = profile::Verify::parse(&verify);
    let (p, ()) = profile::update(|p| {
        let changed = p.verify != verify;
        p.verify = verify;
        (changed, ())
    })
    .map_err(|e| Problem::failed(format!("{e:#}")))?;
    if let Some(host) = &state.services.lock().unwrap().host {
        host.access(p.verify, p.allow_assist);
    }
    Ok(p)
}

/// 收藏 / 取消收藏一台设备（按设备ID）
#[tauri::command]
fn favorite_toggle(code: String) -> Result<profile::Profile, Problem> {
    let (p, _) = profile::update(|p| (true, p.toggle_favorite(&code)))
        .map_err(|e| Problem::failed(format!("{e:#}")))?;
    Ok(p)
}

/// 记一条最近连接（连上之后由界面调用）
#[tauri::command]
fn recent_push(code: String, name: String) -> Result<profile::Profile, Problem> {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (p, ()) = profile::update(|p| {
        let before = p.recent.clone();
        p.push_recent(&code, &name, at);
        (p.recent != before, ())
    })
    .map_err(|e| Problem::failed(format!("{e:#}")))?;
    Ok(p)
}

/// 最近连接里删掉一条 / 全部清掉
#[tauri::command]
fn recent_drop(code: Option<String>) -> Result<profile::Profile, Problem> {
    let (p, ()) = profile::update(|p| {
        let before = p.recent.clone();
        match &code {
            Some(c) => p.drop_recent(c),
            None => p.clear_recent(),
        }
        (p.recent != before, ())
    })
    .map_err(|e| Problem::failed(format!("{e:#}")))?;
    Ok(p)
}

/// 重新问账号服务要一次中转服务器（连接失败时界面会自动调，"重试"按钮也先调这个；
/// 分配变了返回 true，界面再重启生效）
#[tauri::command]
async fn relay_refresh() -> Result<bool, Problem> {
    let auth = accounts::base_url();
    if auth.is_empty() {
        return Ok(false);
    }
    let before = config::relay_now();
    let Some(relay) = relay::resolve(&auth).await else {
        return Ok(false);
    };
    Ok(before != (relay.address(), relay.fingerprint))
}

/// 界面的"重试"（网络状态）：账号服务的分配没变时也立即重连一次中转服务器，
/// 不等退避（每条控制台连接的控制端服务都被叫醒，见 [`ControllerService::retry_now`]）
#[tauri::command]
fn controller_retry(state: tauri::State<'_, AppState>) {
    let mut svcs = state.console_svcs.lock().unwrap();
    // 顺手清掉已经断开的控制台连接
    svcs.retain(|w| {
        if let Some(svc) = w.upgrade() {
            svc.retry_now();
            true
        } else {
            false
        }
    });
}

/// 断开所有正在控制本机的控制端（左栏被控卡点开放大后那一页的按钮）
#[tauri::command]
fn kick_all(state: tauri::State<'_, AppState>) -> Result<(), Problem> {
    let sv = state.services.lock().unwrap();
    let Some(host) = &sv.host else {
        return Err(Problem::failed("the host isn't running"));
    };
    host.send(HostCmd::KickAll);
    Ok(())
}

/// 首页里填的配对码（6 位数字，本机生成的，可以自己改）：写进 `config.toml` 并马上生效。
/// Windows 安装版：配置文件在安装目录里，由服务里的被控端维护（托盘没有写权限），经命名管道交给它
#[tauri::command]
async fn pairing_save(state: tauri::State<'_, AppState>, code: String) -> Result<(), Problem> {
    config::check_pairing(&code).map_err(|e| Problem::failed(format!("{e:#}")))?;
    let code = code.trim().to_string();
    {
        let sv = state.services.lock().unwrap();
        let Some(host) = &sv.host else {
            return Err(Problem::failed("the host isn't running"));
        };
        host.pairing(PairingCmd::Set(code));
    }
    Ok(())
}

/// 重启程序：服务器地址和指纹在启动时读一次（见 [`config::settings`]），改完靠这个生效
#[tauri::command]
fn restart_app(app: AppHandle) {
    // 先放手里的单实例锁：restart 会先拉起新进程、后退出旧进程，
    // 锁不提前释放的话新进程会弹"已经在运行"然后退出（旧进程跟着关窗，看起来像闪退）
    single_instance::release();
    app.restart();
}

/// 控制台切换界面语言
#[tauri::command]
fn set_language(app: AppHandle, lang: Lang) {
    set_lang(&app, lang);
}

/// 控制台和控制端服务之间的 WebSocket 地址：会话、画面、声音都走它，不走 Tauri 的 IPC（见 [`console`]）
#[tauri::command]
async fn console_url(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<String, Problem> {
    state
        .console
        .get_or_try_init(|| console::listen(app.clone()))
        .await
        .cloned()
        .map_err(Problem::failed)
}

/// 读取本机剪贴板文本（用于"粘贴到远端"）
#[tauri::command]
fn clipboard_text() -> Result<String, Problem> {
    clipboard::get_text().map_err(|_| Problem::NoClipboardText)
}

/// 控制台窗口进入 / 退出全屏（各系统要额外处理的地方见 [`fullscreen`]）
#[tauri::command]
fn set_fullscreen(window: tauri::WebviewWindow, on: bool) -> Result<(), Problem> {
    fullscreen::set(&window, on).map_err(Problem::failed)
}

/// 控制台窗口是不是全屏（见 [`fullscreen`]）
#[tauri::command]
fn window_fullscreen(window: tauri::WebviewWindow) -> Result<bool, Problem> {
    fullscreen::is_on(&window).map_err(Problem::failed)
}

/// 本机连接码等被控端状态（控制台首页显示自己的连接码，见 `host-status` 事件）
#[tauri::command]
fn host_status(state: tauri::State<'_, AppState>) -> HostStatus {
    state.hub.borrow().host.clone()
}

/// 在一台电脑自己的窗口里打开远程画面（网页版是新的浏览器标签页）。已经开着就切过去
#[tauri::command]
async fn session_open(
    app: AppHandle,
    code: String,
    settings: serde_json::Value,
    pairing: Option<String>,
    display: Option<u32>,
) -> Result<(), Problem> {
    viewer::open(&app, code, settings, pairing, display)
}

/// 现在开着的远程窗口（控制台左栏"会话中"）
#[tauri::command]
fn session_windows(app: AppHandle) -> Vec<viewer::OpenSession> {
    viewer::list(&app)
}

/// 切到已经开着的远程窗口（`display`：固定看某个显示器的那一个）
#[tauri::command]
fn session_focus(app: AppHandle, code: String, display: Option<u32>) {
    viewer::focus(&app, &code, display);
}

/// 远程窗口里的会话变样了（名字、状态）：更新左栏，并通知控制台
#[tauri::command]
fn session_report(app: AppHandle, code: String, display: Option<u32>, name: String, state: String) {
    viewer::report(&app, &code, display, name, state);
}

// ───────────────────────────── 入口 ─────────────────────────────

/// 选一个 rustls 的加密实现（ring），必须在任何 TLS 连接之前调用。
///
/// 进程里同时有 quinn（ring）和 tokio-tungstenite（native roots）——两边把 rustls 的
/// `aws-lc-rs` / `ring` 两个 feature 都打开了，rustls 0.23 就不再自动挑实现，
/// **第一次用 TLS 时直接 panic**（release 下 `panic = "abort"`，表现为启动后闪退）。
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn run() {
    install_crypto_provider();
    // Windows：安装包和服务管理器用的命令行（--install、--service、--agent……）
    if let Some(code) = winsvc::cli() {
        std::process::exit(code);
    }
    init_logging();
    // 已经有一个在运行（托盘里）：说一句再退出（不说的话看起来像闪退）
    if !single_instance::acquire() {
        single_instance::show_already_running();
        return;
    }
    // Windows：安装好的 Nife Remote 由系统服务运行被控端；发布版必须安装，调试构建直接运行时被控端在本进程里运行
    let service_mode = winsvc::installed_here();
    if !service_mode && !cfg!(debug_assertions) {
        winsvc::show_not_installed();
        return;
    }
    // 配置文件由本进程维护（Windows 安装版由服务里的被控端维护，见 winsvc::agent）：
    // 不存在时按默认配置生成，运行中被删掉了也会重新生成
    if !service_mode {
        if let Err(e) = config::ensure_file() {
            warn!("can't create the configuration file: {e:#}");
        }
        config::keep_file();
    }
    // 配了账号服务的话：每次启动都先问它"中转服务器在哪"，再启动各种服务。
    // 拉不到就保留上一次的值（离线也能连已经配好的服务器）。
    // Windows 安装版：托盘写不了安装目录的 config.toml，分配的值记在内存里供本进程用
    // （见 config::set_relay_override）；文件由服务里的被控端维护，它启动时也会自己问一次
    let auth = accounts::base_url();
    if !auth.is_empty() {
        let _ = tauri::async_runtime::block_on(async { relay::resolve(&auth).await });
    }
    enable_dpi_awareness();
    // 先清理上次残留的目录，再创建本次的（同一个前缀）
    ephemeral::sweep_stale();

    let hub = status::new_hub();
    let app = tauri::Builder::default()
        .manage(AppState {
            hub: hub.clone(),
            services: Mutex::default(),
            webview_dirs: Mutex::default(),
            service_mode,
            console: Default::default(),
            open: Default::default(),
            console_svcs: Mutex::default(),
        })
        // 控制台的麦克风（把本机的麦克风发给对方，见 client/src/lib/mic.ts）：用户在连接里打开了才会用到，
        // 直接允许，不再弹 WebView 自己的询问（控制台的数据目录是临时的，不然每次打开控制台都要问一遍）
        .on_permission_request(|_, kind| match kind {
            PermissionKind::Microphone => PermissionResponse::Allow,
            _ => PermissionResponse::Default,
        })
        .invoke_handler(tauri::generate_handler![
            console_url,
            set_language,
            clipboard_text,
            set_fullscreen,
            window_fullscreen,
            host_status,
            devices_load,
            devices_save,
            pairing_save,
            relay_refresh,
            controller_retry,
            clear_cache,
            kick_all,
            kick_session,
            account_get,
            account_refresh,
            account_change_password,
            account_devices,
            account_heartbeat,
            files_open,
            local_fs_roots,
            local_fs_list,
            local_fs_exists,
            local_fs_open,
            local_fs_read,
            local_fs_write,
            local_fs_close,
            peer_fs_open,
            peer_fs_send,
            peer_fs_close,
            ports_list,
            ports_add,
            ports_start,
            ports_stop,
            ports_remove,
            ports_open,
            account_add_device,
            account_remove_device,
            controller_public_key,
            trust_controllers,
            account_register,
            account_login,
            account_qr_create,
            account_qr_poll,
            account_qr_cancel,
            account_logout,
            profile_get,
            profile_set_allow,
            profile_set_verify,
            favorite_toggle,
            recent_push,
            recent_drop,
            restart_app,
            session_open,
            session_windows,
            session_focus,
            session_report,
        ])
        .setup({
            let hub_for_presence = hub.clone();
            move |app| {
                let handle = app.handle().clone();
                if tray::available() {
                    tray::create(&handle)?;
                }
                // 两个角色同时开：被控端（本机可被连）+ 控制台的控制端身份（去连别人）
                start_services(&handle);
                // 设备的常连接（账号服务）：报到本机控制码，收同账号的设备列表和在线状态
                presence::start(handle.clone(), hub_for_presence.clone());
                // 端口转发的规则变了就推给它的窗口（见 src/ports.rs）
                ports::install(handle.clone());
                // 启动就打开控制台（首页显示本机连接码）；关掉后只剩托盘图标
                open_console(&handle);
                // 启动后静默查一次更新（延迟几秒，不挡启动）；有新版才提示，没有就一声不吭
                {
                    let h = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(8)).await;
                        update::start(h, false);
                    });
                }

                // 状态（或界面语言）变化 → 刷新托盘 / 通知控制台
                let mut rx = hub.subscribe();
                tauri::async_runtime::spawn(async move {
                    let mut lang = None;
                    loop {
                        let st = rx.borrow_and_update().clone();
                        tray::refresh(&handle, &st);
                        // 控制台首页的本机连接码、正在控制本机的控制端
                        let _ = handle.emit_to(CONSOLE, "host-status", &st.host);
                        let cur = i18n::current();
                        if lang.replace(cur) != Some(cur) {
                            if let Some(w) = handle.get_webview_window(CONSOLE) {
                                let _ = w.set_title(&console_title());
                            }
                            // 远程窗口也听这个（它们自己画界面，标题由界面改）
                            let _ = handle.emit("lang-changed", cur);
                        }
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                });
                Ok(())
            }
        })
        .on_window_event(|window, event| {
            if !matches!(event, WindowEvent::Destroyed) {
                return;
            }
            if window.label() == CONSOLE {
                on_console_destroyed(window.app_handle());
            } else if viewer::parse_label(window.label()).is_some() {
                // 远程窗口关掉了：会话跟着断（WebSocket 没了），左栏那一行也撤掉
                viewer::forget(window.app_handle(), window.label());
            }
        })
        .build(tauri::generate_context!())
        .expect("can't initialize Tauri");

    app.run(|app, event| match event {
        // 托盘程序：关闭所有窗口时不退出
        RunEvent::ExitRequested {
            code: None, api, ..
        } => api.prevent_exit(),
        RunEvent::Exit => {
            let state = app.state::<AppState>();
            {
                let mut sv = state.services.lock().unwrap();
                sv.host = None;
                sv.controller = None;
            }
            if let Some(w) = app.get_webview_window(CONSOLE) {
                let _ = w.destroy();
            }
            let dirs: Vec<PathBuf> = std::mem::take(&mut *state.webview_dirs.lock().unwrap());
            for d in dirs {
                ephemeral::remove_with_retry(&d, Duration::from_secs(3));
            }
        }
        _ => {}
    });
}

/// Windows 安装版：被控端在系统服务里运行。打开 Nife Remote 时服务没有运行就启动它；服务停止后托盘也退出。
fn start_service_link(app: &AppHandle, hub: &StatusHub) -> Hosting {
    hub.send_modify(|s| {
        s.service = Some(status::ServiceStatus {
            connected: false,
            running: false,
            elsewhere: false,
            autostart: config::settings().autostart,
        })
    });
    std::thread::spawn(|| {
        if let Err(e) = winsvc::start() {
            warn!("can't start the Nife Remote service: {e:#}");
        }
    });
    let app = app.clone();
    Hosting::Service(winsvc::ipc::AgentLink::start(hub.clone(), move || {
        app.exit(0)
    }))
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("NIFE_REMOTE_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,quinn=warn,quinn_proto=warn"));
    // 只输出到 stderr，绝不写日志文件
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

pub(crate) fn enable_dpi_awareness() {
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        // 清单中已声明；这里再设置一次以防万一（已设置时会返回错误，忽略即可）
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
