//! 同账号两台设备之间的隧道（文件传输、端口转发）：走**账号服务的 WebSocket** 转发，不经过远程会话。
//!
//! 为什么走账号服务（而不是复用会话的那条 QUIC 链路）：
//!
//! * 两端本来就各有一条到账号服务的常连接（见 [`crate::presence`]），不用再建会话、不用配对码；
//! * 服务只转发 `data`（隧道号 + 原样 JSON），协议怎么改都不用动服务端；
//! * 一台设备只要"在线"就能收文件，不需要有人正在看它的画面。
//!
//! 代价：只有**同一个账号**里的设备之间能传（控制码属于别的账号就不行）——界面上会说明。
//!
//! 一条隧道传什么由 [`Kind`] 说：文件传输用 [`crate::host::files`] 读写磁盘，端口转发的数据交给
//! [`crate::ports`]。应答方一开始不知道对面要干什么——隧道里的**第一帧**说了算（端口转发的第一帧
//! 带 `hi: "ports"`，文件传输的第一帧就是一条请求）。这样服务端只在 `fs-open` 里认隧道号，多一种
//! 用途不用改服务端。
//!
//! 两边的角色：发起方（[`Role::Client`]）发请求，应答方（[`Role::Server`]）照做。文件传输的请求 /
//! 回答都是一条 JSON：
//!
//! ```json
//! {"req": 3, "op": "list", "path": "D:\\"}      → {"req": 3, "ok": {...}}
//! {"req": 4, "op": "read", "id": 1, "offset": 0, "len": 2097152}
//!                                              → {"req": 4, "ok": {"data": "<base64>", "eof": false}}
//! {"req": 5, "op": "write", "id": 1, "offset": 0, "data": "<base64>"} → {"req": 5, "ok": null}
//! ```
//!
//! 回答只有 [`Role::Client`] 这一侧才要，直接交给界面（`fs-peer` 事件），由那边对号。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use nife_remote_link::direct::tls::Cert;
use nife_remote_link::filelink::{self, Frame};
use quinn::Connection;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use crate::host::files;

/// 界面收到的一条对端回答（或隧道断了）
const EVENT: &str = "fs-peer";

/// 等服务端回答 `fs-open` 最多这么久（旧版服务端不会回答）
const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// 试 QUIC 文件通道：探针发出去之后等这么久（没通就继续用账号服务那条隧道）
const QUIC_PROBE: Duration = Duration::from_secs(6);
/// 连对面的文件通道，单个地址最多这么久
const QUIC_CONNECT: Duration = Duration::from_secs(4);
/// 一次读最多这么多字节（和界面上的 MAX_CHUNK 一致，client/src/lib/files.ts）
const MAX_CHUNK: u64 = 2 * 1024 * 1024;
/// 开隧道时最多等常连接这么久（刚启动、正在重连的那几秒）
const WAIT_LINK: Duration = Duration::from_secs(8);

/// 这条隧道传什么
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 文件传输（见 [`crate::host::files`]）
    Files,
    /// 端口转发（见 [`crate::ports`]）
    Ports,
    /// 应答方还不知道：等隧道里的第一帧
    Unknown,
}

/// 一条隧道的角色
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// 发起方：发请求、收回答
    Client,
    /// 应答方：按请求读写本机磁盘
    Server,
}

struct Tunnel {
    role: Role,
    /// 传什么（应答方在收到第一帧之前是 [`Kind::Unknown`]）
    kind: Kind,
    /// 应答方打开着的文件（只有文件传输用得上）
    jobs: Arc<Mutex<files::Jobs>>,
    /// 文件通道打通了（QUIC）：有了就走它（二进制、有拥塞控制），没有就走账号服务那条隧道
    quic: Option<Connection>,
    /// 应答方：QUIC 端点的取消句柄。隧道没了这个 sender 跟着丢，等连接的任务也就退了
    quic_stop: Option<watch::Sender<bool>>,
}

struct Registry {
    /// 往账号服务发的通道（连上时才有）
    out: Option<mpsc::Sender<Value>>,
    /// 窗口：QUIC 通道的回答要还给界面（走账号服务那条时是在收消息的地方直接发的）
    app: Option<AppHandle>,
    next_use: u32,
    /// 等 `fs-opened` / `fs-error` 的 `use` 号
    opens: HashMap<u32, oneshot::Sender<Result<u32, String>>>,
    /// 隧道号 → 隧道（两端各有一份，号是服务给的）
    tunnels: HashMap<u32, Tunnel>,
}

fn reg() -> &'static Mutex<Registry> {
    static REG: OnceLock<Mutex<Registry>> = OnceLock::new();
    REG.get_or_init(|| {
        Mutex::new(Registry {
            out: None,
            app: None,
            next_use: 1,
            opens: HashMap::new(),
            tunnels: HashMap::new(),
        })
    })
}

/// 等账号服务的常连接建起来（[`connect`] 装上的那个发送通道），最多 [`WAIT_LINK`]
async fn wait_link() -> Option<mpsc::Sender<Value>> {
    let deadline = tokio::time::Instant::now() + WAIT_LINK;
    loop {
        if let Some(out) = reg().lock().unwrap().out.clone() {
            return Some(out);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 连上账号服务了：换上新的发送通道（旧隧道随之作废，服务那边会通知对面）
pub fn connect(out: mpsc::Sender<Value>, app: Option<AppHandle>) {
    let mut r = reg().lock().unwrap();
    r.out = Some(out);
    r.app = app;
    r.opens.clear();
    r.tunnels.clear();
}

/// 和账号服务的连接断了：命令都发不出去了
pub fn disconnect() {
    let mut r = reg().lock().unwrap();
    r.out = None;
    for (_, tx) in r.opens.drain() {
        let _ = tx.send(Err("账号服务的连接断开了".into()));
    }
    r.tunnels.clear();
    drop(r);
    // 端口转发的监听也要停：隧道随着连接一起没了
    crate::ports::reset();
}

/// 服务推来的一条消息。返回 `true` = 这条是文件传输 / 端口转发的（别的地方不用管）
///
/// `app` 只在文件传输要把回答交给界面时用得上（测试里没有窗口，传 `None`）。
pub fn handle(app: Option<&AppHandle>, value: &Value) -> bool {
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return false;
    };
    match kind {
        "fs-opened" => {
            let use_id = num(value, "use") as u32;
            let tid = num(value, "id") as u32;
            if let Some(tx) = reg().lock().unwrap().opens.remove(&use_id) {
                let _ = tx.send(Ok(tid));
            }
        }
        "fs-error" => {
            let use_id = num(value, "use") as u32;
            let code = value.get("code").and_then(Value::as_str).unwrap_or("failed");
            if let Some(tx) = reg().lock().unwrap().opens.remove(&use_id) {
                let _ = tx.send(Err(reason_text(code)));
            }
        }
        "fs-call" => {
            // 对面要读写这台电脑：登记一条应答隧道，之后按请求干活
            let tid = num(value, "id") as u32;
            reg().lock().unwrap().tunnels.insert(tid, new_tunnel(Role::Server, Kind::Unknown));
            let from = value.get("from").and_then(Value::as_str).unwrap_or("");
            debug!(tid, from, "serving a tunnel to another device");
        }
        "fs-data" => {
            let tid = num(value, "id") as u32;
            let data = value.get("data").cloned().unwrap_or(Value::Null);
            let found = {
                let r = reg().lock().unwrap();
                r.tunnels
                    .get(&tid)
                    .map(|t| (t.role, t.kind, t.jobs.clone()))
            };
            // 隧道已经没了：丢掉
            let Some((role, mut kind, jobs)) = found else {
                return true;
            };
            // 应答方：第一帧决定这条隧道传什么（端口转发的第一帧带 `hi: "ports"`）
            if kind == Kind::Unknown {
                let hi = data.get("hi").and_then(Value::as_str).unwrap_or("");
                kind = if hi == "ports" { Kind::Ports } else { Kind::Files };
                if let Some(t) = reg().lock().unwrap().tunnels.get_mut(&tid) {
                    t.kind = kind;
                }
            }
            let hi = data.get("hi").and_then(Value::as_str).unwrap_or("");
            // 对面要用 QUIC 文件通道：开一个端点等它连过来。
            // 这条隧道原来的 JSON 通道照常留着——QUIC 连不上（不在同一个内网、对面防火墙没放行）
            // 就继续走它，只是慢，不至于传不了
            if role == Role::Server && hi == "quic-probe" {
                let peer = data.get("cert").and_then(Value::as_str).unwrap_or("").to_owned();
                serve_quic(tid, &jobs, &peer);
                return true;
            }
            // 发起方：对面把它的地址和证书指纹发来了，连过去（连不上就算了）
            if role == Role::Client && hi == "quic" {
                connect_quic(tid, &data);
                return true;
            }
            if kind == Kind::Ports {
                // 端口转发的数据、开 / 关连接都由 ports 模块处理（它自己起任务搬字节）
                crate::ports::on_data(tid, &data);
                return true;
            }
            match role {
                // 应答方：读 / 写磁盘（可能慢），放到阻塞线程池，别挡住连接本身
                Role::Server => {
                    let out = reg().lock().unwrap().out.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let reply = answer(&jobs, &data);
                        if let Some(out) = out {
                            let _ = out.try_send(json!({"type": "fs-send", "id": tid, "data": reply}));
                        }
                    });
                }
                // 发起方：交给界面对号
                Role::Client => {
                    if let Some(app) = app {
                        let _ = app.emit(EVENT, json!({"tid": tid, "data": data}));
                    }
                }
            }
        }
        "fs-gone" => {
            let tid = num(value, "id") as u32;
            let reason = value.get("reason").and_then(Value::as_str).unwrap_or("closed");
            let kind = reg()
                .lock()
                .unwrap()
                .tunnels
                .remove(&tid)
                .map(|t| t.kind)
                .unwrap_or(Kind::Files);
            if kind == Kind::Ports {
                // 监听的那一头：这条隧道没了，对应的规则停掉
                crate::ports::tunnel_gone(tid);
                return true;
            }
            if let Some(app) = app {
                let _ = app.emit(EVENT, json!({"tid": tid, "gone": reason}));
            }
        }
        _ => return false,
    }
    true
}

fn num(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// 服务给的错误码 → 给用户看的句子（前端会再翻一次，这里只给个兜底）
fn reason_text(code: &str) -> String {
    match code {
        "peerOffline" => "对方不在线，或者不在这个账号里".into(),
        // 账号服务给设备之间的隧道设了上限（帧长、字节速率、隧道数），超了就拒
        "tooFast" => "传输太快，被账号服务限了一下，稍后重试".into(),
        "tooManyTunnels" => "同账号的文件传输连接太多了，先关掉几个".into(),
        other => other.to_owned(),
    }
}

/// 开一条隧道：`code` 是对方控制码，返回隧道号
pub async fn open(code: &str, kind: Kind) -> Result<u32, String> {
    // 常连接还没建起来（刚启动、或正在退避重连）：等一会儿再试。
    // 以前是一上来就报"还没连上账号服务"：从打开程序到连上账号服务要一两秒，
    // 这期间点开文件传输就直接失败，看着像坏了
    let Some(out) = wait_link().await else {
        // 分清楚是"没登录"还是"连不上"：两个都是"还没连上"，但一个是没登录、
        // 一个是网络或账号服务的事，界面上一句笼统的话看不出该去查什么
        return Err(if crate::accounts::token().is_none() {
            "还没登录账号".into()
        } else {
            "连不上账号服务：看一下网络，或者账号服务是不是停了".into()
        });
    };
    let (use_id, rx) = {
        let mut r = reg().lock().unwrap();
        r.next_use += 1;
        let use_id = r.next_use;
        let (tx, rx) = oneshot::channel();
        r.opens.insert(use_id, tx);
        (use_id, rx)
    };
    if out
        .send(json!({"type": "fs-open", "to": code, "use": use_id}))
        .await
        .is_err()
    {
        return Err("账号服务的连接断开了".into());
    }
    // 服务端还是旧版本时不认识 `fs-open`，一个字都不会回：不能一直等下去
    let reply = tokio::time::timeout(OPEN_TIMEOUT, rx).await;
    match reply {
        Err(_) => Err("账号服务没有回应：请确认它已经更新到支持文件传输的版本".into()),
        Ok(Ok(Ok(tid))) => {
            insert_tunnel(tid, Role::Client, kind);
            // 文件传输：先试试 QUIC 那条路（二进制、有拥塞控制、同一内网时不经任何服务器）。
            // 几秒内没通就算了，继续用账号服务这条隧道
            if kind == Kind::Files {
                probe_quic(tid).await;
            }
            Ok(tid)
        }
        Ok(Ok(Err(e))) => Err(e),
        Ok(Err(_)) => Err("账号服务的连接断开了".into()),
    }
}

fn new_tunnel(role: Role, kind: Kind) -> Tunnel {
    Tunnel {
        role,
        kind,
        jobs: Arc::new(Mutex::new(files::Jobs::default())),
        quic: None,
        quic_stop: None,
    }
}

/// 登记一条隧道。
///
/// 单独一个函数、不把锁拿到外面用：`Registry` 里有 `Arc<Mutex<Jobs>>` 这类东西，
/// 整个 `Registry` 不是 `Sync`，于是 `MutexGuard` 也不是 `Send`——
/// 只要它活过任何一个 `.await`，所在的 future 就不能丢给别的线程
fn insert_tunnel(tid: u32, role: Role, kind: Kind) {
    let mut r = reg().lock().unwrap();
    r.tunnels.insert(tid, new_tunnel(role, kind));
}

/// 发一条请求（`data` 原样交给对面）。
///
/// 文件传输的隧道打通了 QUIC 文件通道的话就走它（一个请求一条流，天然并发），
/// 回答照原来的形状（`fs-peer` 事件）交给界面，界面分不出来走了哪条路。
pub fn send(tid: u32, data: Value) -> Result<(), String> {
    let (out, quic, app) = {
        let r = reg().lock().unwrap();
        (
            r.out.clone(),
            r.tunnels.get(&tid).and_then(|t| t.quic.clone()),
            r.app.clone(),
        )
    };
    if let Some(conn) = quic {
        let app = app;
        tauri::async_runtime::spawn(async move {
            let reply = quic_request(&conn, data).await;
            if let Some(app) = app {
                let _ = app.emit(EVENT, json!({"tid": tid, "data": reply}));
            }
        });
        return Ok(());
    }
    let out = out.ok_or("还没连上账号服务")?;
    out.try_send(json!({"type": "fs-send", "id": tid, "data": data}))
        .map_err(|_| "账号服务的发送队列满了".to_owned())
}

/// 发一条数据，**排队满了就等**。
///
/// 端口转发必须用它：`send` 是塞不进就报错，丢一块字节上层的协议就乱了（文件传输是一问一答，
/// 丢一块只会重试，所以那边用 `send` 就够）。
pub async fn send_wait(tid: u32, data: Value) -> Result<(), String> {
    let out = reg().lock().unwrap().out.clone().ok_or("还没连上账号服务")?;
    out.send(json!({"type": "fs-send", "id": tid, "data": data}))
        .await
        .map_err(|_| "账号服务的连接断开了".to_owned())
}

/// 关掉隧道（对面会收到 `fs-gone`）
pub fn close(tid: u32) {
    let (out, tunnel) = {
        let mut r = reg().lock().unwrap();
        (r.out.clone(), r.tunnels.remove(&tid))
    };
    if let Some(t) = tunnel {
        // 应答方：关掉所有打开着的文件（写完的要落盘）
        if t.role == Role::Server && t.kind != Kind::Ports {
            let mut jobs = t.jobs.lock().unwrap();
            for id in jobs.ids() {
                jobs.close(id);
            }
        }
    }
    if let Some(out) = out {
        let _ = out.try_send(json!({"type": "fs-close", "id": tid}));
    }
}

/// 应答方：按一条请求干活，返回回答
fn answer(jobs: &Arc<Mutex<files::Jobs>>, data: &Value) -> Value {
    let req = data.get("req").cloned().unwrap_or(Value::from(0));
    let op = data.get("op").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let offset = num(data, "offset");
    let id = num(data, "id") as u32;

    // 每一项都是 `Result<Value, String>`：失败也回一条，界面才知道哪一步不行
    let result: Result<Value, String> = match op {
        "roots" => {
            let (places, home) = files::roots();
            Ok(json!({"places": places, "home": home}))
        }
        "list" => match files::list(&text("path")) {
            Ok((path, parent, entries)) => {
                Ok(json!({"path": path, "parent": parent, "entries": entries, "error": null}))
            }
            Err(e) => Ok(json!({"path": text("path"), "parent": null, "entries": [], "error": e})),
        },
        "exists" => Ok(json!(files::exists(&text("path")))),
        "open" => {
            let write = data.get("write").and_then(Value::as_bool).unwrap_or(false);
            jobs.lock()
                .unwrap()
                .open(id, &text("path"), write)
                .map(Value::from)
        }
        "read" => {
            // 上限和界面上的 MAX_CHUNK 一致（client/src/lib/files.ts）：再大也会被账号服务
            // 的单帧上限（4 MB）卡住，base64 之后要乘 4/3
            let len = num(data, "len").min(2 * 1024 * 1024) as u32;
            jobs.lock().unwrap().read(id, offset, len).map(|(bytes, eof)| {
                json!({
                    "data": base64::engine::general_purpose::STANDARD.encode(&bytes),
                    "eof": eof,
                })
            })
        }
        "write" => base64::engine::general_purpose::STANDARD
            .decode(text("data").as_bytes())
            .map_err(|e| e.to_string())
            .and_then(|bytes| jobs.lock().unwrap().write(id, offset, &bytes))
            .map(|()| Value::Null),
        "close" => {
            jobs.lock().unwrap().close(id);
            Ok(Value::Null)
        }
        other => Err(format!("unknown operation {other}")),
    };
    match result {
        Ok(ok) => json!({"req": req, "ok": ok}),
        Err(err) => {
            warn!(op, "file transfer request failed: {err}");
            json!({"req": req, "err": err})
        }
    }
}

// ───────────────────────── QUIC 文件通道 ─────────────────────────
//
// 为什么要另开一条：原来文件字节走账号服务的 WebSocket，每块都要 base64 + JSON 解析一遍，
// 而且对面是个单进程 asyncio 服务，还要顺带管登录、扫码、在线状态。
// 现在文件字节走两端之间的一条 QUIC 连接：二进制、有拥塞控制、一个请求一条流（天然并发）。
//
// 握手：
//   发起方 → 账号服务隧道 → 应答方：{"hi": "quic-probe", "cert": <本端证书指纹>}
//   应答方 → 账号服务隧道 → 发起方：{"hi": "quic", "cert": <自己的指纹>, "addrs": [...]}
//   发起方按地址连过去，TLS 双向认证（和会话直连同一套，见 nife_remote_link::direct::tls）
//
// 连不上（不在同一个内网、对面防火墙没放行）**不算失败**：继续走账号服务那条隧道，
// 功能一样，只是慢。所以这里没有"切换"的概念，两条路一直在。

/// 证书指纹的十六进制
fn hex(bytes: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let text = text.trim().as_bytes();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let nib = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        *slot = nib(text[i * 2])? << 4 | nib(text[i * 2 + 1])?;
    }
    Some(out)
}

/// 发起方：发个探针说"我想走 QUIC"，附上本端证书的指纹。
/// 对面的回答由 [`handle`] 里的 `hi: "quic"` 分支接手去连；这里只等一会儿，没通就放弃
async fn probe_quic(tid: u32) {
    let cert = match Cert::generate() {
        Ok(c) => c,
        Err(e) => {
            debug!("no certificate for the file channel: {e:#}");
            return;
        }
    };
    if send(tid, json!({"hi": "quic-probe", "cert": hex(cert.fingerprint)})).is_err() {
        return;
    }
    for _ in 0..(QUIC_PROBE.as_millis() / 100) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if reg()
            .lock()
            .unwrap()
            .tunnels
            .get(&tid)
            .is_some_and(|t| t.quic.is_some())
        {
            info!(tid, "file transfer is on the QUIC channel");
            return;
        }
    }
    debug!(tid, "the peer isn't reachable over QUIC; staying on the account service");
}

/// 应答方：开一个文件通道端点，把地址和证书指纹告诉对面，等它连过来，
/// 然后在这条连接上按请求读写本机磁盘
fn serve_quic(tid: u32, jobs: &Arc<Mutex<files::Jobs>>, peer: &str) {
    let Some(want) = unhex(peer) else {
        warn!(tid, "the peer didn't send a usable certificate fingerprint");
        return;
    };
    let cert = match Cert::generate() {
        Ok(c) => c,
        Err(e) => {
            warn!(tid, "can't generate the file channel certificate: {e:#}");
            return;
        }
    };
    let (endpoint, addr) = match filelink::listen(&cert) {
        Ok(v) => v,
        Err(e) => {
            warn!(tid, "can't open the file channel endpoint: {e:#}");
            return;
        }
    };
    let mut addrs: Vec<String> = filelink::candidates(&endpoint)
        .into_iter()
        .map(|a| a.to_string())
        .collect();
    if !addrs.contains(&addr.to_string()) {
        addrs.push(addr.to_string());
    }
    let out = reg().lock().unwrap().out.clone();
    let Some(out) = out else { return };
    if out
        .try_send(json!({
            "type": "fs-send",
            "id": tid,
            "data": {"hi": "quic", "cert": hex(cert.fingerprint), "addrs": addrs},
        }))
        .is_err()
    {
        warn!(tid, "can't tell the peer where the file channel is");
        return;
    }
    debug!(tid, %addr, "waiting for the peer on the file channel");
    // 隧道没了（`fs-gone`、对面关掉、连接断了）：`tunnels` 里那一项被丢掉，
    // 这个 sender 跟着丢，下面那个 select 也就醒了
    let (stop, mut stopped) = watch::channel(false);
    if let Some(t) = reg().lock().unwrap().tunnels.get_mut(&tid) {
        t.quic_stop = Some(stop);
    }
    let jobs = jobs.clone();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = stopped.changed() => {}
            conn = filelink::accept(&endpoint, want) => match conn {
                Ok(conn) => {
                    info!(tid, "the file channel is connected");
                    let _ = filelink::serve(conn, quic_handler(jobs)).await;
                }
                Err(e) => debug!(tid, "the file channel handshake failed: {e:#}"),
            },
        }
    });
}

/// 发起方：连对面的文件通道。挨个地址试；连不上就算了（继续走账号服务那条隧道）
fn connect_quic(tid: u32, data: &Value) {
    let Some(want) = data.get("cert").and_then(Value::as_str).and_then(unhex) else {
        return;
    };
    let addrs: Vec<SocketAddr> = data
        .get("addrs")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().and_then(|s| s.parse().ok()))
                .collect()
        })
        .unwrap_or_default();
    if addrs.is_empty() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let cert = match Cert::generate() {
            Ok(c) => c,
            Err(_) => return,
        };
        // 连别人不需要监听，但端点总得有一个（顺手绑个端口而已）
        let (endpoint, _) = match filelink::listen(&cert) {
            Ok(v) => v,
            Err(_) => return,
        };
        for addr in addrs {
            match tokio::time::timeout(QUIC_CONNECT, filelink::connect(&endpoint, &cert, want, addr))
                .await
            {
                Ok(Ok(conn)) => {
                    debug!(tid, %addr, "connected to the peer's file channel");
                    if let Some(t) = reg().lock().unwrap().tunnels.get_mut(&tid) {
                        t.quic = Some(conn);
                    }
                    return;
                }
                _ => continue,
            }
        }
        debug!(tid, "none of the peer's file channel addresses answered");
    });
}

/// 界面那边的操作名 → 帧的操作号
fn filelink_op(name: &str) -> Option<u8> {
    match name {
        "roots" => Some(filelink::OP_ROOTS),
        "list" => Some(filelink::OP_LIST),
        "exists" => Some(filelink::OP_EXISTS),
        "open" => Some(filelink::OP_OPEN),
        _ => None,
    }
}

/// 帧的操作号 → 界面那边的操作名（[`answer`] 认的是名字）
fn filelink_name(op: u8) -> &'static str {
    match op {
        filelink::OP_ROOTS => "roots",
        filelink::OP_LIST => "list",
        filelink::OP_EXISTS => "exists",
        filelink::OP_OPEN => "open",
        _ => "",
    }
}

/// 发起方：把界面发来的一条 JSON 请求翻译成帧发过去，回答再翻译回界面认的形状。
///
/// 界面上看到的和走账号服务时一模一样（`{req, ok}` / `{req, err}`），分不出来走了哪条路
async fn quic_request(conn: &Connection, req: Value) -> Value {
    let rid = num(&req, "req") as u32;
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    let (fop, payload) = match op {
        "read" => {
            let mut p = Vec::with_capacity(16);
            p.extend_from_slice(&(num(&req, "id") as u32).to_be_bytes());
            p.extend_from_slice(&num(&req, "offset").to_be_bytes());
            p.extend_from_slice(&(num(&req, "len").min(MAX_CHUNK) as u32).to_be_bytes());
            (filelink::OP_READ, p)
        }
        "write" => {
            let bytes =
                match STANDARD.decode(req.get("data").and_then(Value::as_str).unwrap_or("")) {
                    Ok(b) => b,
                    Err(e) => return json!({"req": rid, "err": e.to_string()}),
                };
            let mut p = Vec::with_capacity(12 + bytes.len());
            p.extend_from_slice(&(num(&req, "id") as u32).to_be_bytes());
            p.extend_from_slice(&num(&req, "offset").to_be_bytes());
            p.extend_from_slice(&bytes);
            (filelink::OP_WRITE, p)
        }
        "close" => {
            let mut p = Vec::with_capacity(4);
            p.extend_from_slice(&(num(&req, "id") as u32).to_be_bytes());
            (filelink::OP_CLOSE, p)
        }
        other => match filelink_op(other) {
            Some(fop) => {
                let mut v = req.clone();
                if let Some(map) = v.as_object_mut() {
                    map.remove("req");
                }
                (fop, serde_json::to_vec(&v).unwrap_or_default())
            }
            None => return json!({"req": rid, "err": format!("unknown operation {other}")}),
        },
    };
    let frame = match filelink::request(conn, rid, fop, payload).await {
        Ok(f) => f,
        Err(e) => return json!({"req": rid, "err": e.to_string()}),
    };
    if frame.payload.first() == Some(&filelink::ERR) {
        return json!({"req": rid, "err": String::from_utf8_lossy(&frame.payload[1..]).to_string()});
    }
    match fop {
        filelink::OP_READ => {
            let eof = frame.payload.get(1).is_some_and(|b| *b == 1);
            let bytes = frame.payload.get(2..).unwrap_or(&[]);
            json!({"req": rid, "ok": {"data": STANDARD.encode(bytes), "eof": eof}})
        }
        filelink::OP_WRITE | filelink::OP_CLOSE => json!({"req": rid, "ok": null}),
        // 其余的：负载就是回答本身（应答方那边直接复用了原来那套 JSON）
        _ => {
            serde_json::from_slice(&frame.payload).unwrap_or_else(|_| json!({"req": rid, "ok": null}))
        }
    }
}

/// 应答方：QUIC 连接上来的请求。读写那几个搬原始字节（不过 base64），
/// 其余的直接交给原来那套 [`answer`]
fn quic_handler(
    jobs: Arc<Mutex<files::Jobs>>,
) -> impl Fn(Frame) -> Frame + Clone + Send + Sync + 'static {
    move |frame: Frame| -> Frame {
        match frame.op {
            filelink::OP_READ => {
                let id = u32_at(&frame.payload, 0);
                let offset = u64_at(&frame.payload, 4);
                let len = u32_at(&frame.payload, 12);
                let payload = match jobs.lock().unwrap().read(id, offset, len) {
                    Ok((bytes, eof)) => {
                        let mut p = Vec::with_capacity(bytes.len() + 2);
                        p.push(filelink::OK);
                        p.push(u8::from(eof));
                        p.extend_from_slice(&bytes);
                        p
                    }
                    Err(e) => error_payload(&e),
                };
                Frame { req: frame.req, op: frame.op, payload }
            }
            filelink::OP_WRITE => {
                let id = u32_at(&frame.payload, 0);
                let offset = u64_at(&frame.payload, 4);
                let rest = frame.payload.get(12..).unwrap_or(&[]);
                let payload = match jobs.lock().unwrap().write(id, offset, rest) {
                    Ok(()) => vec![filelink::OK],
                    Err(e) => error_payload(&e),
                };
                Frame { req: frame.req, op: frame.op, payload }
            }
            filelink::OP_CLOSE => {
                let id = u32_at(&frame.payload, 0);
                jobs.lock().unwrap().close(id);
                Frame { req: frame.req, op: frame.op, payload: vec![filelink::OK] }
            }
            _ => {
                // roots / list / exists / open：负载是 JSON，回答也是 JSON，直接复用原来那套
                let mut data = frame.json().unwrap_or_else(|_| json!({}));
                if let Some(map) = data.as_object_mut() {
                    map.insert("req".to_string(), json!(frame.req));
                    map.insert("op".to_string(), json!(filelink_name(frame.op)));
                }
                Frame {
                    req: frame.req,
                    op: frame.op,
                    payload: serde_json::to_vec(&answer(&jobs, &data)).unwrap_or_default(),
                }
            }
        }
    }
}

/// 出错时的负载：`[1][说明]`（读写那两个操作的结果是裸字节，没法用字段表示失败）
fn error_payload(e: &str) -> Vec<u8> {
    let mut p = Vec::with_capacity(1 + e.len());
    p.push(filelink::ERR);
    p.extend_from_slice(e.as_bytes());
    p
}

/// 负载里某个偏移上的 4 字节（大端）；不够就按 0 算
fn u32_at(p: &[u8], at: usize) -> u32 {
    let Some(slice) = p.get(at..at + 4) else {
        return 0;
    };
    u32::from_be_bytes(slice.try_into().unwrap_or([0; 4]))
}

/// 负载里某个偏移上的 8 字节（大端）
fn u64_at(p: &[u8], at: usize) -> u64 {
    let Some(slice) = p.get(at..at + 8) else {
        return 0;
    };
    u64::from_be_bytes(slice.try_into().unwrap_or([0; 8]))
}
