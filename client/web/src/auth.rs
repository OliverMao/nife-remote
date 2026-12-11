//! 可选的访问密码（`NIFE_REMOTE_WEB_PASSWORD`）。
//!
//! 用浏览器自带的 HTTP Basic 登录框（用户名随意），不需要单独的登录页。登录成功后再发一个 Cookie：
//! 并不是所有浏览器都会在 WebSocket 握手时带上 Basic 凭据，Cookie 则一定会带。
//! Cookie 的值由密码推导而来，所以服务重启后不用重新登录；改密码后旧的 Cookie 立即失效。

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, SET_COOKIE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use sha2::{Digest, Sha256};

use crate::http::{App, Conn};

const COOKIE_NAME: &str = "nife_remote_auth";

pub struct Auth {
    password: String,
    token: String,
}

impl Auth {
    pub fn new(password: String) -> Self {
        let token = hex(&Sha256::digest(
            [b"nife-remote-web-session\0".as_slice(), password.as_bytes()].concat(),
        ));
        Self { password, token }
    }

    /// 请求带着有效的 Cookie
    fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|kv| kv.trim().strip_prefix(COOKIE_NAME)?.strip_prefix('='))
            .any(|v| same(v, &self.token))
    }

    /// `None`：没有提供密码；`Some(ok)`：提供了，是否正确
    fn basic(&self, headers: &HeaderMap) -> Option<bool> {
        let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
        let (scheme, encoded) = value.trim().split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .ok()?;
        let decoded = String::from_utf8_lossy(&decoded);
        // 用户名随意，只看密码
        let password = decoded.split_once(':').map_or("", |(_, p)| p);
        Some(same(password, &self.password))
    }

    fn set_cookie(&self, secure: bool) -> HeaderValue {
        let secure = if secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{COOKIE_NAME}={}; Path=/; HttpOnly; SameSite=Strict{secure}",
            self.token
        ))
        .expect("valid cookie")
    }
}

/// 中间件：没有设置密码时直接放行；手机启动链接换来的 Cookie 只放行手机页和 WebSocket
pub async fn check(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    // /launch 自己验启动令牌（见 crate::launch::open），不能先被网页控制台的密码挡住。
    // /controller-key 是公开的控制端公钥，账号服务需要读到它才能自动信任网页控制台。
    if matches!(req.uri().path(), "/launch" | "/controller-key") {
        return next.run(req).await;
    }
    let Some(auth) = &app.auth else {
        return next.run(req).await;
    };
    if auth.cookie_ok(req.headers()) {
        return next.run(req).await;
    }
    // 手机的启动 Cookie 只开手机控制页（和它要用的静态资源、/ws）；
    // 不能顺带打开桌面网页控制台的 index.html（那里有文件传输和端口转发）
    if mobile_path(req.uri().path())
        && app
            .launch
            .as_ref()
            .is_some_and(|l| l.cookie_ok(req.headers()))
    {
        return next.run(req).await;
    }
    match auth.basic(req.headers()) {
        Some(true) => {
            let secure = req.extensions().get::<Conn>().is_some_and(|c| c.tls);
            let mut res = next.run(req).await;
            res.headers_mut()
                .append(SET_COOKIE, auth.set_cookie(secure));
            res
        }
        Some(false) => {
            // 密码错误：放慢一点，让暴力猜测更难
            tokio::time::sleep(Duration::from_millis(500)).await;
            unauthorized()
        }
        None => unauthorized(),
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(
            WWW_AUTHENTICATE,
            HeaderValue::from_static(r#"Basic realm="Nife Remote", charset="UTF-8""#),
        )],
        "Nife Remote: password required",
    )
        .into_response()
}

/// 手机启动 Cookie 允许访问的路径：手机页、它加载的静态资源、控制端 WebSocket
fn mobile_path(path: &str) -> bool {
    path == "/mobile.html"
        || path == "/ws"
        || path == "/logo.png"
        || path.starts_with("/assets/")
}

/// 比较时间与内容无关（先各自取哈希，再逐字节比较）
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}


