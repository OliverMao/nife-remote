//! 设备的常连接：一条 WebSocket 连到账号服务，报到（控制码、名字、系统），列表变了就去拉全量。
//!
//! 为什么不用 HTTP 心跳（见 `server/auth/app/presence.py`）：设备一上线 / 下线，
//! 别的设备马上知道；控制码属于哪个账号也在这条连接上定下来。
//!
//! 但是**读不走这条连接**：服务端只推一句“列表变了”（`{"type": "changed"}`），
//! 真正的列表由这边走 HTTP `GET /auth/devices` 拉（[`push_devices`]，连续变化合成一次）。
//! 之前是服务端推全量、界面直接用那份，而界面的 30 秒轮询又走 HTTP——
//! 两边字段不一致时（HTTP 那份把名字丢了）名字就隔 30 秒被清空一次。
//! 现在读只有一个来源，推送只是个“该刷新了”的信号。
//!
//! 生命周期跟着登录和本机控制码走：
//!
//! * 没登录 → 什么都不做，过几秒再看一眼；
//! * 登录了 → 连上，拿到控制码就报一次（`hello`），控制码变了（换了码、被控端重启）再报一次；
//! * 连接断了（网络、服务重启）→ 退避重连；登录凭证换了（改密码）→ 断开重连；
//! * 退出时连接关掉，服务那边马上把它标成离线。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::accounts;
use crate::status::{AppStatus, StatusHub};

type WsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// 界面收到的设备列表（`account-devices` 事件）：见 [`push_devices`]
const EVENT: &str = "account-devices";
/// 断线之后等多久再连（指数退避，封顶）
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// 保活：这么久没有别的事就发一个 ping（服务回 pong）
const PING_EVERY: Duration = Duration::from_secs(30);
/// 收到“列表变了”之后等多久再去拉：几台设备同时上下线时合成一次请求
const REFETCH_DELAY: Duration = Duration::from_millis(250);

/// 启动设备连接（托盘启动时调用一次，之后自己重连）
pub fn start(app: AppHandle, hub: StatusHub) {
    tauri::async_runtime::spawn(async move {
        let mut host = hub.subscribe();
        let mut backoff = RETRY_MIN;
        loop {
            let Some(token) = accounts::token() else {
                // 没登录：等它登录（登录之后最迟几秒就连上）
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            };
            let base = accounts::base_url();
            if base.is_empty() {
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
            match serve(&app, &base, &token, &mut host).await {
                // 正常结束（登录凭证换了、退出）：马上重连一次
                Ok(()) => backoff = RETRY_MIN,
                Err(e) => {
                    warn!("can't keep the device connection: {e:#}");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(RETRY_MAX);
                    continue;
                }
            }
        }
    });
}

/// 连上并一直服务到断开。`Ok` = 该重连（凭证变了），`Err` = 出错了（退避后再试）
async fn serve(
    app: &AppHandle,
    base: &str,
    token: &str,
    host: &mut tokio::sync::watch::Receiver<AppStatus>,
) -> anyhow::Result<()> {
    let mut ws = connect(base, token).await?;
    info!(%base, "connected to the account service");
    // 文件传输也走这条连接：别处（Tauri 命令、应答方）往这个通道里塞消息。
    // 这一句必须紧跟在连上之后：晚一步的话，这段时间里开文件传输会得到"还没连上账号服务"
    let (out, mut outgoing) = mpsc::channel::<Value>(32);
    crate::peer::connect(out, Some(app.clone()));
    // 连上就把账号里的设备列表拉一份给界面（不等下一次变化）。
    // 放到后台任务里：拉列表是一个 HTTP 请求，不能挡住下面的收发循环（文件传输、打洞都靠它）
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            push_devices(&app).await;
        });
    }
    // 报到的控制码：没见过 / 变了就再报一次
    let mut told: Option<u32> = None;
    // 已经有一次“去拉全量”在排队了吗（连续的变化合成一次）
    let pending = Arc::new(AtomicBool::new(false));
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // 连上就先报一次（控制码已经有了的话）。借用要在这里结束（`watch::Ref` 不是 Send）
    let known = host.borrow().host.code;
    if let Some(code) = known {
        hello(&mut ws, code).await?;
        told = Some(code);
    }

    let result = loop {
        tokio::select! {
            // 文件传输的消息、控制台命令都从这里出去
            Some(payload) = outgoing.recv() => {
                ws.send(Message::Text(payload.to_string().into())).await?;
            }
            message = ws.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    if on_text(app, &text, &pending) {
                        schedule_refetch(app, pending.clone());
                    }
                }
                Some(Ok(Message::Close(_))) | None => {
                    debug!("the account service closed the device connection");
                    break Ok(());
                }
                Some(Err(e)) => break Err(e.into()),
                _ => {}
            },
            _ = host.changed() => {
                let code = host.borrow_and_update().host.code;
                if code != told {
                    if let Some(code) = code {
                        hello(&mut ws, code).await?;
                    }
                    told = code;
                }
            }
            _ = ping.tick() => {
                ws.send(Message::Text(json!({"type":"ping"}).to_string().into())).await?;
                // 登录凭证换了（改密码之后服务会作废旧凭证）：断开重连
                if accounts::token().as_deref() != Some(token) {
                    break Ok(());
                }
            }
        }
    };
    // 这条连接上的文件传输隧道全断了：让界面别再等
    crate::peer::disconnect();
    result
}

/// 报到：控制码、本机名字、系统。`proto: 2` 告诉服务端“列表变了只推一句，我自己去 HTTP 拉全量”
async fn hello<S>(ws: &mut S, code: u32) -> anyhow::Result<()>
where
    S: SinkExt<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let (name, os) = crate::sysinfo::host_identity();
    let payload = json!({
        "type": "hello",
        "code": format!("{code:06}"),
        "name": name,
        "os": os,
        "proto": 2,
    });
    ws.send(Message::Text(payload.to_string().into())).await?;
    info!(code, "reported this device to the account service");
    Ok(())
}

/// 服务推来的消息。返回 `true` 表示“设备列表变了，该去拉一份全量”
fn on_text(app: &AppHandle, text: &str, pending: &AtomicBool) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    // 文件传输的消息（fs-*）交给 peer 模块，别的不理
    if crate::peer::handle(Some(app), &value) {
        return false;
    }
    match value.get("type").and_then(Value::as_str) {
        // 老服务端（或还没升级的那台）推的全量列表：直接用
        Some("devices") => {
            if let Err(e) = app.emit(EVENT, &value) {
                debug!("can't send the device list to the window: {e}");
            }
            false
        }
        // 新服务端只说“变了”：已经在等一次拉取了就不再排队
        Some("changed") => !pending.swap(true, Ordering::SeqCst),
        Some("controllers") => {
            if let Err(e) = app.emit("account-controllers", &value) {
                debug!("can't send the trusted controller keys to the window: {e}");
            }
            false
        }
        Some("error") => {
            warn!("the account service refused this device: {value}");
            false
        }
        _ => false,
    }
}

/// 收到“列表变了”：等 [`REFETCH_DELAY`] 再去拉全量（几台设备同时上下线时合成一次）
fn schedule_refetch(app: &AppHandle, pending: Arc<AtomicBool>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(REFETCH_DELAY).await;
        pending.store(false, Ordering::SeqCst);
        push_devices(&app).await;
    });
}

/// 把账号里的设备列表拉一份推给界面：读永远以 HTTP 为准，推送只当“该刷新了”的信号
async fn push_devices(app: &AppHandle) {
    match accounts::devices().await {
        Ok(list) => {
            if let Err(e) = app.emit(EVENT, &json!({ "devices": list })) {
                debug!("can't send the device list to the window: {e}");
            }
        }
        Err(e) => debug!("can't load the devices of the account: {e:#}"),
    }
}

/// 连上账号服务：凭证走 `Authorization` 请求头，不放 URL——URL 里的 token 会被
/// nginx、反代原样记进 access log。服务端还是老版本（只认 `?token=`）时会拒绝握手，
/// 那就退回旧方式再连一次，不会因为服务端没升级就连不上。
async fn connect(base: &str, token: &str) -> anyhow::Result<WsStream> {
    match tokio_tungstenite::connect_async(request(base, token, true)?).await {
        Ok((ws, _)) => Ok(ws),
        Err(first) => {
            let (ws, _) = tokio_tungstenite::connect_async(request(base, token, false)?)
                .await
                .map_err(|_| anyhow::anyhow!("can't reach the account service: {first:#}"))?;
            warn!(
                "the account service refused the Authorization header; falling back to ?token= \
                 (upgrade the auth service to keep the token out of its access log)"
            );
            Ok(ws)
        }
    }
}

fn request(base: &str, token: &str, with_header: bool) -> anyhow::Result<Request> {
    let url = socket_url(base, if with_header { "" } else { token });
    // 先让 tungstenite 生成完整的握手请求（Host / Connection / Upgrade /
    // Sec-WebSocket-Version / Sec-WebSocket-Key 这五个头缺一不可），再往上加 Authorization。
    //
    // 不能自己 `Request::builder().uri(..)` 拼一个：`IntoClientRequest for Request` 是原样返回，
    // 不补任何头；而握手时 `generate_request()` 要求 `Sec-WebSocket-Key` 必顼存在，
    // 否则就是 `ProtocolError::InvalidHeader`——我一开始就是这么写的，
    // 结果两条路（带不带头）都握手失败，常连接永远建不起来，
    // 界面那边就一直是"还没连上账号服务"
    let mut request = url
        .as_str()
        .into_client_request()
        .context("building the device connection request")?;
    if with_header {
        request.headers_mut().insert(
            tokio_tungstenite::tungstenite::http::header::AUTHORIZATION,
            format!("Bearer {token}")
                .parse()
                .context("bad authorization header")?,
        );
    }
    Ok(request)
}

/// `{base}/auth/ws`，带凭证时附 `?token=`（只给老服务端兜底）
fn socket_url(base: &str, token: &str) -> String {
    let base = base.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("wss://{base}")
    };
    if token.is_empty() {
        format!("{ws}/auth/ws")
    } else {
        format!("{ws}/auth/ws?token={token}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 修复前是怎么坏的：手搓的 `Request` 缺握手必须的头，连本地服务都连不上
    ///
    /// 这是"还没连上账号服务"的真正原因——它不是网络问题，也不是启动慢：
    /// 两条路（带 Authorization 头 / 带 ?token=）都是手搓的请求，都缺 `Sec-WebSocket-Key`，
    /// 于是常连接永远建不起来。
    #[tokio::test]
    async fn a_hand_built_request_cannot_handshake_but_ours_can() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = tokio_tungstenite::accept_async(stream).await;
                });
            }
        });

        // 1) 手搓：只有 Authorization，没有 Host / Connection / Upgrade / Version / Key
        let hand_built = Request::builder()
            .uri(format!("ws://{addr}/auth/ws"))
            .header("Authorization", "Bearer token")
            .body(())
            .unwrap();
        let err = tokio_tungstenite::connect_async(hand_built)
            .await
            .expect_err("手搓的请求应该连不上");
        let text = format!("{err}").to_lowercase();
        assert!(
            text.contains("header") || text.contains("key"),
            "失败原因应该是缺握手头，实际是：{err}"
        );

        // 2) 我们的 request()：握手头齐全
        let (ws, _) = tokio_tungstenite::connect_async(request(&format!("http://{addr}"), "token", true).unwrap())
            .await
            .expect("修好之后应该能连上");
        drop(ws);
    }

    /// 两种凭证方式都要能连：带 Authorization 头（新）、带 ?token=（老服务端兜底）
    #[tokio::test]
    async fn both_credential_styles_handshake() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = tokio_tungstenite::accept_async(stream).await;
                });
            }
        });
        let base = format!("http://{addr}");

        for with_header in [true, false] {
            let request = request(&base, "tok 123", with_header).unwrap();
            // 五个必须的头一个都不能少
            for name in [
                "host",
                "connection",
                "upgrade",
                "sec-websocket-version",
                "sec-websocket-key",
            ] {
                assert!(
                    request.headers().contains_key(name),
                    "with_header={with_header} 缺 {name}"
                );
            }
            assert_eq!(
                request.headers().contains_key("authorization"),
                with_header,
                "Authorization 头只在 with_header 时出现"
            );
            let (ws, _) = tokio_tungstenite::connect_async(request)
                .await
                .map_err(|e| format!("with_header={with_header}: {e}"))
                .unwrap();
            drop(ws);
        }
    }

    /// URL 的拼法：https → wss、http → ws，末尾带不带斜杠都行
    #[test]
    fn socket_urls() {
        assert_eq!(
            socket_url("https://auth.example.com", ""),
            "wss://auth.example.com/auth/ws"
        );
        assert_eq!(
            socket_url("https://auth.example.com/", "abc"),
            "wss://auth.example.com/auth/ws?token=abc"
        );
        assert_eq!(socket_url("http://127.0.0.1:8080", ""), "ws://127.0.0.1:8080/auth/ws");
    }
}
