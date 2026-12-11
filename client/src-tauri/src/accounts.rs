//! 账号：登录、注册、退出、账号下的设备列表。**账号在中转服务器旁边的账号服务里**（`server/auth`，FastAPI + JSON 文件），
//! 这个文件只是客户端：HTTP 调用 + 把登录凭证存在本机 `session.json`（和 `config.toml` 同一个目录）。
//!
//! ```text
//! POST {auth}/auth/register  {name, password} → {token, user}
//! POST {auth}/auth/login     {name, password} → {token, user}
//! POST {auth}/auth/qr                            → {ticket, content, image, expiresAt, ttl}
//! GET  {auth}/auth/qr/<ticket>                   → {state, token?, user?}（手机确认后拿到凭证）
//! POST {auth}/auth/qr/<ticket>/cancel            → 取消这次扫码
//! POST {auth}/auth/logout    Bearer <token>
//! GET  {auth}/auth/me        Bearer <token> → {user}
//! GET  {auth}/auth/devices   Bearer <token> → {revision, devices}
//! POST {auth}/auth/devices   Bearer <token> {code, key}   → 登记一台（只动这一台）
//! DELETE {auth}/auth/devices/<code>            → 移除一台（只动这一台）
//! ```
//!
//! 设备的增删用上面这两个单设备接口，不再用“读全量 → 本地改 → `PUT` 全量”：
//! 两台设备各自这么干一次，后写的会把先写的刚登记的设备连同公钥、名字一并冲掉。
//!
//! 账号服务的地址**只有一个来源**：编译进程序的常量（见 [`DEFAULT_AUTH`]）。编译时由 `build.rs` 决定——
//! 环境变量 `NIFE_REMOTE_AUTH` > `client/.env` > 默认的正式服务。运行时不读环境变量、不读 `config.toml`，
//! 界面上也改不了、看不到——装好的客户端只会连打包时那个账号服务。
//!
//! 密码从不落盘：只有服务端知道盐和摘要，本机只保存登录凭证（`session.json`，权限 600）。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nife_remote_link::Problem;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// 账号服务地址：`build.rs` 编译时从环境变量 / `.env` 读出来写进程序（都没有就用正式服务），运行期间不变
const DEFAULT_AUTH: &str = env!("NIFE_REMOTE_AUTH");

const FILE_NAME: &str = "session.json";
/// 请求超时（账号服务很快，超过就是连不上）
const TIMEOUT: Duration = Duration::from_secs(10);

/// 账号里的一台设备：控制码 + 那台设备的控制台端到端公钥（登录同一个账号的设备用它互相认，不用配对码）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountDevice {
    pub code: String,
    pub key: String,
    /// 这台设备现在在线（设备的 WebSocket 还连着，或最近 90 秒内发过心跳）
    pub online: bool,
    /// 设备名。以前这个结构体里没有名字和系统：HTTP 拿回来的名字在反序列化时被丢掉，
    /// 而界面每 30 秒就会用这份列表覆盖一次 store，于是 WebSocket 推来的名字隔 30 秒
    /// 就被清空一次——看上去就像“设备名不同步”。
    #[serde(default)]
    pub name: String,
    /// 系统（同上）
    #[serde(default)]
    pub os: String,
}

/// 一台设备的说明（`/auth/me` 里随账号一起下来的）：本机没连过的设备也能先显示名字
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountDeviceInfo {
    pub name: String,
    pub os: String,
}

/// 服务端返回的条目：新版本是 `{code, key}`，旧版本只有控制码
#[derive(Deserialize)]
#[serde(untagged)]
enum DeviceEntry {
    Code(String),
    Full(AccountDevice),
}

impl DeviceEntry {
    fn into_device(self) -> AccountDevice {
        match self {
            DeviceEntry::Code(code) => AccountDevice {
                code,
                key: String::new(),
                online: false,
                name: String::new(),
                os: String::new(),
            },
            DeviceEntry::Full(d) => d,
        }
    }
}

/// 给界面看的账号信息（不含密码，也没有盐和摘要——那些只在服务端）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub devices: Vec<String>,
    /// 这个账号是微信扫码创建 / 登录的（见 server/auth 的 /auth/wx/login）
    #[serde(default)]
    pub wechat: bool,
    /// 账号有没有密码。微信账号一开始没有；老版本服务端不返回这个字段，按"有密码"处理
    #[serde(default = "password_by_default")]
    pub has_password: bool,
    /// 微信昵称（只用于显示；没有就是内部自动生成的名字）
    #[serde(default)]
    pub nickname: Option<String>,
    /// 账号登记的额外受信控制端公钥（网页控制台 / 手机页）：同账号被控端不用输配对码
    #[serde(default)]
    pub controllers: Vec<String>,
    /// 每台设备的名字、系统（控制码 → 说明）：打开界面第一次渲染就能显示名字，
    /// 不必等设备列表那次请求回来
    #[serde(default)]
    pub device_info: std::collections::BTreeMap<String, AccountDeviceInfo>,
}

fn password_by_default() -> bool {
    true
}

/// 本机保存的登录状态
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Session {
    /// 登录凭证（服务端可以作废）
    token: Option<String>,
    /// 上次拿到的账号信息（离线时界面还能显示"已登录 xxx"）
    user: Option<AccountInfo>,
}

#[derive(Deserialize)]
struct AuthResponse {
    token: String,
    user: AccountInfo,
}

#[derive(Deserialize)]
struct UserResponse {
    user: AccountInfo,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
}

// ───────────────────────── 地址 ─────────────────────────

/// 账号服务的地址（末尾不带 `/`）
pub fn base_url() -> String {
    trim(DEFAULT_AUTH.to_string())
}

/// 账号服务地址可用的那个地址，没配置就报错（界面照这个提示"这个版本没有配置账号服务"）
fn base() -> Result<String> {
    let url = base_url();
    if url.is_empty() {
        bail!(Problem::Account {
            code: "no_service".into()
        });
    }
    Ok(url)
}

fn trim(mut url: String) -> String {
    while url.ends_with('/') {
        url.pop();
    }
    url
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .context("building the HTTP client")
}

// ───────────────────────── 接口 ─────────────────────────

/// 注册（成功后直接登录）
pub async fn register(name: &str, password: &str) -> Result<AccountInfo> {
    let r = client()?
        .post(format!("{}/auth/register", base()?))
        .json(&serde_json::json!({ "name": name, "password": password }))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    let auth: AuthResponse =
        serde_json::from_value(body).context("unexpected reply from the account service")?;
    save_session(Session {
        token: Some(auth.token),
        user: Some(auth.user.clone()),
    })?;
    info!(account = %auth.user.name, "registered on the account service");
    Ok(auth.user)
}

/// 登录
pub async fn login(name: &str, password: &str) -> Result<AccountInfo> {
    let r = client()?
        .post(format!("{}/auth/login", base()?))
        .json(&serde_json::json!({ "name": name, "password": password }))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    let auth: AuthResponse =
        serde_json::from_value(body).context("unexpected reply from the account service")?;
    save_session(Session {
        token: Some(auth.token),
        user: Some(auth.user.clone()),
    })?;
    info!(account = %auth.user.name, "logged in");
    Ok(auth.user)
}

// ───────────────────────── 微信扫码登录 ─────────────────────────

/// 扫码登录票据（`POST /auth/qr`）：服务端直接生成微信小程序码，桌面端显示 `image` 后轮询 [`qr_poll`]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QrTicket {
    pub ticket: String,
    /// 旧版二维码内容：`niferemote://login/<ticket>` 或网页地址；新客户端不画它，只做兼容
    #[serde(default)]
    pub content: String,
    /// 微信小程序码（`data:image/png;base64,…`）；生成失败时为空
    #[serde(default)]
    pub image: String,
    /// 小程序码生成失败的原因（`wx_code_page_invalid` 等）；成功时没有
    #[serde(default)]
    pub image_error: Option<String>,
    /// 服务端是否处于微信 mock 模式（mock 不会生成真实小程序码）
    #[serde(default)]
    pub mock: bool,
    /// 过期时刻（Unix 秒）
    pub expires_at: i64,
    /// 还剩几秒
    pub ttl: i64,
}

/// 轮询结果：`pending` / `scanned` / `confirmed` / `canceled` / `expired`
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QrPoll {
    pub state: String,
    pub expires_at: i64,
    pub ttl: i64,
    /// `confirmed` 时是登录后的账号（凭证此时已经写进 `session.json`）
    pub account: Option<AccountInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QrPollReply {
    state: String,
    #[serde(default)]
    expires_at: i64,
    #[serde(default)]
    ttl: i64,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    user: Option<AccountInfo>,
}

/// 申请一张小程序码登录的票据。顺便告诉服务端这台电脑的名字，手机上确认时显示。
pub async fn qr_create() -> Result<QrTicket> {
    let name = crate::sysinfo::host_identity().0;
    let r = client()?
        .post(format!("{}/auth/qr", base()?))
        // 服务端要先去微信换 access_token 再生成小程序码，可能比普通账号请求慢
        .timeout(Duration::from_secs(25))
        .json(&serde_json::json!({ "name": name }))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    serde_json::from_value(body).context("unexpected QR reply from the account service")
}

/// 轮询票据。`confirmed` 时把服务端发来的凭证存进本机，并返回账号信息。
pub async fn qr_poll(ticket: &str) -> Result<QrPoll> {
    let ticket = check_ticket(ticket)?;
    let r = client()?
        .get(format!("{}/auth/qr/{ticket}", base()?))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    let reply: QrPollReply =
        serde_json::from_value(body).context("unexpected QR reply from the account service")?;
    let mut account = None;
    if reply.state == "confirmed" {
        let token = reply
            .token
            .filter(|t| !t.is_empty())
            .context("the account service confirmed the sign-in without a token")?;
        let user = reply
            .user
            .context("the account service confirmed the sign-in without a user")?;
        save_session(Session {
            token: Some(token),
            user: Some(user.clone()),
        })?;
        info!(account = %user.name, "logged in with a mini program code");
        account = Some(user);
    }
    Ok(QrPoll {
        state: reply.state,
        expires_at: reply.expires_at,
        ttl: reply.ttl,
        account,
    })
}

/// 取消这次扫码登录（桌面端关掉登录窗口 / 小程序码过期时调用；失败也不要紧）
pub async fn qr_cancel(ticket: &str) -> Result<()> {
    let ticket = check_ticket(ticket)?;
    let r = client()?
        .post(format!("{}/auth/qr/{ticket}/cancel", base()?))
        .send()
        .await
        .context("can't reach the account service")?;
    check(r).await?;
    Ok(())
}

/// 票据是服务端发的 URL-safe 随机串；顺便挡住拼进 URL 的怪字符
fn check_ticket(ticket: &str) -> Result<&str> {
    let ticket = ticket.trim();
    if ticket.is_empty()
        || !ticket
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("invalid QR ticket");
    }
    Ok(ticket)
}

/// 退出登录：让服务端作废凭证，然后清掉本机的
pub async fn logout() -> Result<()> {
    let session = load_session();
    if let Some(token) = session.token.clone().filter(|_| !base_url().is_empty()) {
        // 连不上也要退出（本机凭证先删掉）
        let sent = client().and_then(|c| {
            Ok(c.post(format!("{}/auth/logout", base_url()))
                .bearer_auth(token)
                .send())
        });
        match sent {
            Ok(req) => {
                if let Err(e) = req.await {
                    warn!("can't tell the account service about the logout: {e}");
                }
            }
            Err(e) => warn!("can't build the logout request: {e:#}"),
        }
    }
    save_session(Session::default())
}

/// 现在登录的账号（本机记着的；没有就是 `None`）
pub fn current() -> Option<AccountInfo> {
    load_session().user
}

/// 打开界面时刷新一下账号信息（凭证还能用就用服务端的，过期了就当成没登录）
pub async fn refresh() -> Option<AccountInfo> {
    let session = load_session();
    let token = session.token.clone()?;
    if base_url().is_empty() {
        return session.user;
    }
    let r = client()
        .ok()?
        .get(format!("{}/auth/me", base_url()))
        .bearer_auth(token)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        // 凭证过期 / 被作废：清掉本机的登录状态
        if r.status().as_u16() == 401 {
            let _ = save_session(Session::default());
        }
        return session.user;
    }
    let body: UserResponse = r.json().await.ok()?;
    let _ = save_session(Session {
        token: session.token,
        user: Some(body.user.clone()),
    });
    Some(body.user)
}

/// 账号下的设备列表（"本账号设备"：登录同一个账号的设备）
pub async fn devices() -> Result<Vec<AccountDevice>> {
    let session = load_session();
    let Some(token) = session.token else {
        bail!(Problem::Account {
            code: "not_signed_in".into()
        });
    };
    let r = client()?
        .get(format!("{}/auth/devices", base()?))
        .bearer_auth(token)
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    parse_devices(body)
}

/// 设备列表接口的返回：`{revision, devices}`（`revision` 是写接口的乐观锁版本，这里不用）
fn parse_devices(body: serde_json::Value) -> Result<Vec<AccountDevice>> {
    let list: Vec<DeviceEntry> = serde_json::from_value(
        body.get("devices")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([])),
    )
    .context("unexpected device list from the account service")?;
    Ok(list.into_iter().map(DeviceEntry::into_device).collect())
}

/// 现在登录凭证（没有登录、或者旧版本没存时是 `None`）：设备连接用它连账号服务
pub fn token() -> Option<String> {
    load_session().token
}

/// 这台设备报到（每 30 秒一次）：账号里的其它设备据此看到它在线。
///
/// 时带上了本机名字和系统：名字以前只有设备的 WebSocket 报到时才写，
/// 于是“改了计算机名不重启就永远不更新”、“WebSocket 断了名字一直是旧的”。
pub async fn heartbeat(code: &str) -> Result<()> {
    let session = load_session();
    let Some(token) = session.token else {
        bail!(Problem::Account {
            code: "not_signed_in".into()
        });
    };
    let (name, os) = crate::sysinfo::host_identity();
    let r = client()?
        .post(format!("{}/auth/heartbeat", base()?))
        .bearer_auth(token)
        .json(&serde_json::json!({ "code": code, "name": name, "os": os }))
        .send()
        .await
        .context("can't reach the account service")?;
    check(r).await?;
    Ok(())
}

/// 把一台设备登记到账号里（只动这一台）。
///
/// 以前这里是“读全量 → 本地加一条 → `PUT` 全量”：两台设备各自这么干一次，
/// 后写的那台会把先写的刚登记的设备连同公钥、名字、在线状态一并删掉，
/// 而且被删的那台不会自己补回来（报到只在控制码变化时重发）。
pub async fn add_device(code: &str, key: &str) -> Result<Vec<AccountDevice>> {
    let code = check_code(code)?;
    let session = load_session();
    let Some(token) = session.token else {
        bail!(Problem::Account {
            code: "not_signed_in".into()
        });
    };
    let r = client()?
        .post(format!("{}/auth/devices", base()?))
        .bearer_auth(token)
        .json(&serde_json::json!({ "code": code, "key": key }))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    parse_devices(body)
}

/// 把一台设备从账号里移除（只动这一台；它下次登录还会自己登记回来）
pub async fn remove_device(code: &str) -> Result<Vec<AccountDevice>> {
    let code = check_code(code)?;
    let session = load_session();
    let Some(token) = session.token else {
        bail!(Problem::Account {
            code: "not_signed_in".into()
        });
    };
    let r = client()?
        .delete(format!("{}/auth/devices/{code}", base()?))
        .bearer_auth(token)
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    parse_devices(body)
}

/// 控制码要拼进 URL：只放行 6 位数字（与 `devices::valid_code` 一致）
fn check_code(code: &str) -> Result<&str> {
    let code = code.trim();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) || code.starts_with('0') {
        bail!("invalid device code");
    }
    Ok(code)
}

/// 改密码：要验旧的，成功后服务端作废所有旧凭证并给这一台发新的
pub async fn change_password(old_password: &str, new_password: &str) -> Result<AccountInfo> {
    let session = load_session();
    let Some(token) = session.token else {
        bail!(Problem::Account {
            code: "not_signed_in".into()
        });
    };
    let r = client()?
        .post(format!("{}/auth/password", base()?))
        .bearer_auth(token)
        .json(&serde_json::json!({ "old_password": old_password, "new_password": new_password }))
        .send()
        .await
        .context("can't reach the account service")?;
    let body = check(r).await?;
    let token = body
        .get("token")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if token.is_empty() {
        bail!("the account service didn't return a new login token");
    }
    // 新版本服务端会把更新后的账号一起返回（微信账号第一次设密码后 hasPassword 变了）；老版本只有 token
    let user = body
        .get("user")
        .and_then(|v| serde_json::from_value::<AccountInfo>(v.clone()).ok())
        .or(session.user)
        .unwrap_or(AccountInfo {
            id: String::new(),
            name: String::new(),
            created_at: 0,
            devices: Vec::new(),
            wechat: false,
            has_password: true,
            nickname: None,
            controllers: Vec::new(),
            device_info: Default::default(),
        });
    save_session(Session {
        token: Some(token),
        user: Some(user.clone()),
    })?;
    info!(account = %user.name, "password changed");
    Ok(user)
}

/// 服务端的错误信息直接给界面看
async fn check(r: reqwest::Response) -> Result<serde_json::Value> {
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str(&text).context("unexpected reply from the account service");
    }
    let body = serde_json::from_str::<ErrorBody>(&text)
        .ok()
        .map(|e| e.error);
    match body {
        // 服务端的错误码：界面按它显示本地化的说法
        Some(e) if !e.code.is_empty() => bail!(Problem::Account { code: e.code }),
        Some(e) if !e.message.is_empty() => bail!("{}", e.message),
        _ => bail!("the account service answered {status}"),
    }
}

// ───────────────────────── 本机保存的登录状态 ─────────────────────────

fn path() -> Option<PathBuf> {
    Some(crate::config::path()?.with_file_name(FILE_NAME))
}

fn resolve() -> Option<PathBuf> {
    path()
}

fn cache() -> &'static Mutex<Session> {
    static CACHE: std::sync::OnceLock<Mutex<Session>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(read_from(resolve().as_deref())))
}

fn load_session() -> Session {
    cache().lock().unwrap().clone()
}

fn save_session(next: Session) -> Result<()> {
    let mut guard = cache().lock().unwrap();
    if *guard != next {
        if let Some(path) = resolve() {
            write_to(&path, &next)?;
        }
        *guard = next;
    }
    Ok(())
}

fn read_from(path: Option<&Path>) -> Session {
    let Some(path) = path else {
        return Session::default();
    };
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            warn!("{}: {e}; treating it as signed out", path.display());
            Session::default()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Session::default(),
        Err(e) => {
            warn!("{}: {e}", path.display());
            Session::default()
        }
    }
}

fn write_to(path: &Path, session: &Session) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(session).context("serializing the session")?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(())
}
