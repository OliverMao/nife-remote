//! 手机控制的一次性启动链接（账号服务签，这里验）。
//!
//! 小程序用 `web-view` 打开独立的手机控制页（`/mobile.html`），链接由账号服务的 `POST /auth/web/launch` 签发：
//!
//! ```text
//! base64url(JSON) "." base64url(HMAC-SHA256(secret, base64url(JSON)))
//! JSON: {"sub":"用户id","code":"6 位设备ID","exp":Unix 秒,"jti":"随机串","settings":{…}}
//! ```
//!
//! 两个服务用同一个 `NIFE_REMOTE_LAUNCH_SECRET`。验证通过后发一个短期 Cookie，之后同一浏览器里
//! 的页面、静态文件和 WebSocket 都凭它访问（手机控制页免登录，不用网页控制台的访问密码）。`jti` 只用一次；
//! 链接只对签名里的那台设备有效。
//!
//! 不配密钥时 `/launch` 返回 404：可以退回到账号服务直接给的 `/mobile.html?session=` 链接（网页控制台没有密码时）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::http::header::{COOKIE as COOKIE_HEADER, HeaderMap, HeaderValue, SET_COOKIE};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;

/// 启动链接换来的 Cookie 名字
pub const COOKIE: &str = "nife_remote_launch";
/// Cookie 有效期：手机控制一次会话通常不会超过两小时
const SESSION_TTL: u64 = 2 * 60 * 60;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Deserialize)]
pub struct Claims {
    /// 账号服务里的用户 id（目前只用于日志）
    pub sub: String,
    /// 要控制的设备（6 位控制码）
    pub code: String,
    pub exp: u64,
    /// 一次性编号：同一个启动链接只能换一次 Cookie
    pub jti: String,
    /// 手机端的画质预设，原样写进 `?session=`（手机控制页会校验）
    #[serde(default)]
    pub settings: serde_json::Value,
}

pub struct Launcher {
    secret: Vec<u8>,
    /// 用过的启动令牌：jti → 过期时刻
    used: Mutex<HashMap<String, u64>>,
    /// 发出去的 Cookie：随机值 → 过期时刻
    sessions: Mutex<HashMap<String, u64>>,
}

impl Launcher {
    pub fn new(secret: String) -> Self {
        Self {
            secret: secret.into_bytes(),
            used: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// 验证启动令牌：签名、有效期、设备、一次性
    pub fn verify(&self, token: &str, code: &str) -> Result<Claims, &'static str> {
        let (body, signature) = token.split_once('.').ok_or("malformed launch token")?;
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| "malformed launch token")?;
        let mut mac =
            HmacSha256::new_from_slice(&self.secret).map_err(|_| "invalid launch secret")?;
        mac.update(body.as_bytes());
        mac.verify_slice(&signature)
            .map_err(|_| "bad launch signature")?;

        let payload = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| "malformed launch token")?;
        let claims: Claims =
            serde_json::from_slice(&payload).map_err(|_| "malformed launch token")?;
        let now = now();
        if claims.exp <= now {
            return Err("launch token expired");
        }
        if claims.code != code {
            return Err("launch token is for another device");
        }

        let mut used = self.used.lock().unwrap();
        used.retain(|_, exp| *exp > now);
        if used.contains_key(&claims.jti) {
            return Err("launch token already used");
        }
        used.insert(claims.jti.clone(), claims.exp);
        Ok(claims)
    }

    /// 发一个新的浏览器会话 Cookie
    pub fn new_session(&self) -> (String, u64) {
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let token = URL_SAFE_NO_PAD.encode(raw);
        let expires_at = now() + SESSION_TTL;
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, exp| *exp > now());
        sessions.insert(token.clone(), expires_at);
        (token, expires_at)
    }

    /// 请求带着有效的启动 Cookie（之后静态文件、WebSocket 都靠它，免登录）
    pub fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        let Some(token) = cookie(headers) else {
            return false;
        };
        let now = now();
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, exp| *exp > now);
        sessions.get(token).is_some_and(|exp| *exp > now)
    }

    pub fn cookie_header(&self, token: &str, expires_at: u64, secure: bool) -> String {
        let max_age = expires_at.saturating_sub(now());
        let secure = if secure { "; Secure" } else { "" };
        format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE_HEADER)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| {
            let kv = kv.trim();
            kv.strip_prefix(COOKIE)?.strip_prefix('=')
        })
        .next()
}

/// `GET /launch?token=…&code=…`：手机 web-view 打开这个地址。
///
/// 验证通过后发启动 Cookie，并跳到独立的手机控制页（`/mobile.html?session=…&mobile=1`），
/// 前端会按 `session` 自动连到那台设备；账号服务在发链接前已把网页控制台公钥登记到账号，通常同账号首次也免配对，失败时才回退到窗口里输配对码。
pub async fn open(
    State(app): State<Arc<crate::http::App>>,
    Extension(conn): Extension<crate::http::Conn>,
    uri: axum::http::Uri,
) -> Response {
    let Some(launcher) = &app.launch else {
        return (StatusCode::NOT_FOUND, "mobile launch isn't enabled").into_response();
    };
    let Some(query) = uri.query() else {
        return (StatusCode::BAD_REQUEST, "missing launch token").into_response();
    };
    let (Some(token), Some(code)) = (query_param(query, "token"), query_param(query, "code"))
    else {
        return (
            StatusCode::BAD_REQUEST,
            "missing launch token or device code",
        )
            .into_response();
    };
    let code = code.trim();
    if !is_code(code) {
        return (StatusCode::BAD_REQUEST, "invalid device code").into_response();
    }
    let claims = match launcher.verify(&token, code) {
        Ok(claims) => claims,
        Err(reason) => {
            tracing::info!(reason, "rejected a mobile launch link");
            return (StatusCode::UNAUTHORIZED, "invalid or expired launch link").into_response();
        }
    };
    let session = json!({
        "code": code,
        "display": null,
        "settings": mobile_settings(&claims.settings),
        "pairing": null,
    });
    let location = format!(
        "/mobile.html?session={}&mobile=1",
        urlencoding::encode(&session.to_string())
    );
    let (cookie, expires_at) = launcher.new_session();
    tracing::info!(user = %claims.sub, %code, "mobile launch accepted");
    let mut res = Redirect::to(&location).into_response();
    if let Ok(value) = HeaderValue::from_str(&launcher.cookie_header(&cookie, expires_at, conn.tls))
    {
        res.headers_mut().append(SET_COOKIE, value);
    }
    res
}

fn is_code(code: &str) -> bool {
    code.len() == 6 && !code.starts_with('0') && code.bytes().all(|b| b.is_ascii_digit())
}

/// 从原始 query 里取一个参数（只用在启动链接的两个短参数上，不引入 axum 的 query 特性）
fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k != key {
            return None;
        }
        Some(
            urlencoding::decode(v)
                .map(std::borrow::Cow::into_owned)
                .unwrap_or_else(|_| v.to_string()),
        )
    })
}

/// 只接受前端认得的画质；账号服务给的预设无效时退回一个保守的默认值
fn mobile_settings(value: &serde_json::Value) -> serde_json::Value {
    let fallback = json!({
        "fps": 20,
        "bitrateKbps": 2500,
        "maxShort": 900,
        "adaptive": true,
        "codec": "h264",
    });
    let Some(obj) = value.as_object() else {
        return fallback;
    };
    let number = |key: &str, min: u64, max: u64| {
        obj.get(key)
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|n| (min..=max).contains(&n))
    };
    let codec_ok = matches!(
        obj.get("codec").and_then(serde_json::Value::as_str),
        Some("h264" | "h265" | "av1")
    );
    let adaptive_ok = obj
        .get("adaptive")
        .and_then(serde_json::Value::as_bool)
        .is_some();
    if number("fps", 1, 120)
        && number("bitrateKbps", 100, 200_000)
        && number("maxShort", 0, 4096)
        && adaptive_ok
        && codec_ok
    {
        value.clone()
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 由 Python（server/auth/app/launch.py）生成的真实令牌，用来检查两边格式一致。
    /// secret = "test-launch-secret"，exp = 2100-01-01（4102444800）。
    const VECTOR: &str = "eyJzdWIiOiJ1MSIsImNvZGUiOiIxMjM0NTYiLCJleHAiOjQxMDI0NDQ4MDAsImp0aSI6InZlY3RvciIsInNldHRpbmdzIjp7ImZwcyI6MjAsImJpdHJhdGVLYnBzIjoyNTAwLCJtYXhTaG9ydCI6OTAwLCJhZGFwdGl2ZSI6dHJ1ZSwiY29kZWMiOiJoMjY0In19.71UkRIxr4a7IsClhYkfJzLT-sK3xwbwxy42y3s304tI";

    fn test_launcher() -> Launcher {
        Launcher::new("test-launch-secret".into())
    }

    #[test]
    fn verifies_the_python_vector_once() {
        let l = test_launcher();
        let claims = l
            .verify(VECTOR, "123456")
            .expect("the vector should verify");
        assert_eq!(claims.sub, "u1");
        assert_eq!(claims.code, "123456");
        assert_eq!(claims.settings["codec"], "h264");
        // 同一个 jti 只能用一次
        assert!(l.verify(VECTOR, "123456").is_err());
    }

    #[test]
    fn rejects_wrong_device_tampering_and_expiry() {
        let l = test_launcher();
        assert!(l.verify(VECTOR, "654321").is_err());

        let (body, sig) = VECTOR.split_once('.').unwrap();
        let tampered = format!("{body}x.{sig}");
        assert!(l.verify(&tampered, "123456").is_err());

        let expired = sign(
            "test-launch-secret",
            &format!(
                r#"{{"sub":"u1","code":"123456","exp":{},"jti":"old","settings":{{}}}}"#,
                now().saturating_sub(1)
            ),
        );
        assert!(l.verify(&expired, "123456").is_err());
    }

    #[test]
    fn launch_cookie_round_trip() {
        let l = test_launcher();
        let (token, exp) = l.new_session();
        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE_HEADER,
            format!("{COOKIE}={token}; other=1").parse().unwrap(),
        );
        assert!(l.cookie_ok(&headers));
        assert!(l.cookie_header(&token, exp, true).contains("; Secure"));
    }

    fn sign(secret: &str, payload: &str) -> String {
        let body = URL_SAFE_NO_PAD.encode(payload.as_bytes());
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        format!(
            "{body}.{}",
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        )
    }
}
