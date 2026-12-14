"""HTTP 接口（给桌面客户端和以后的网页用）。

```
POST /auth/register   {name, password}          → {token, user}
POST /auth/login      {name, password}          → {token, user}
POST /auth/wx/login   {code, nickname?}         → {token, user}      （小程序直接登录）
POST /auth/qr          {name?}                   → {ticket, content, image?, imageError?, expiresAt, ttl}
GET  /auth/qr/<ticket>                          → {state, client?, …}，confirmed 时带 token
POST /auth/qr/<ticket>/scan                     → {state: "scanned"}
POST /auth/qr/<ticket>/confirm {code,nickname?} → {state: "confirmed", token, user}
POST /auth/qr/<ticket>/cancel                   → {state: "canceled"}
POST /auth/web/launch  {code}                   → {url, expiresAt, signed}（小程序 web-view 控制页）
POST /auth/logout     Bearer <token>            → {ok: true}
GET  /auth/me         Bearer <token>            → {user}
GET  /auth/devices    Bearer <token>            → {devices: [{code, key, name, os, online}]}
POST /auth/devices    Bearer <token> {code, key?}        → {devices}（只登记这一台）
PATCH /auth/devices/<code>  Bearer <token> {key?, name?, os?} → {devices}（只改这一台）
DELETE /auth/devices/<code> Bearer <token>               → {devices}（只移除这一台）
POST /auth/heartbeat  Bearer <token> {code, name?, os?}  → {devices}
WS   /auth/ws         Authorization: Bearer <token>      ← 设备报到（见下；老客户端仍可用 ?token=）
POST /admin/login     {password}                          → {token, expiresIn}（管理后台登录，见 admin.py）
GET  /admin                                           → 管理后台页面（HTML）
GET  /admin/api/overview|accounts|devices             → 后台数据（X-Admin-Token 请求头）
POST /admin/api/bind    X-Admin-Token {code, accountId} → {ok}（改绑 / 新绑一台）
POST /admin/api/unbind  X-Admin-Token {code}            → {ok}（解绑）
GET  /relay                                     → {relay: {address, fingerprint}}
GET  /health                                    → {ok: true, users: n, version}
```

设备只有这三个单设备接口，没有"整表替换"：之前那个 `PUT /auth/devices` 要求客户端
"读全量 → 本地改 → 写全量"，两台设备同时登记时后写的会把先写的连公钥带名字一并冲掉。
要整表同步就自己逐台 `POST` / `DELETE`。

* 微信扫码登录：`POST /auth/qr` 生成**微信小程序码**（`getwxacodeunlimit`，scene = ticket）→
  微信扫码直接打开小程序 `pages/scan/scan` → 用户确认 → 小程序 `scan` + `confirm`（code 换 openid）
  → 桌面端轮询 `GET /auth/qr/<ticket>` 拿到 token。同一个 openid 永远回到同一个账号，设备（控制码）
  也就绑在这个微信身份上。详见 [`qrlogin`](qrlogin.py) 和 [`wechat`](wechat.py)。
  `content` 仍保留给旧客户端/旧小程序做二维码兜底；新客户端只显示 `image`（小程序码）。

* 错误一律是 `{"error": {"code": "...", "message": "..."}}`，HTTP 状态码同时对应
  （`400` 参数不对 / 重名 / 密码不对，`401` 凭证失效，`403` 关闭注册，`404` 没这个账号，`429` 太多次登录失败）。
* 登录失败做过频率限制：同一个来源 IP 一分钟内最多 10 次失败，超过返回 `429`。
* 账号文件是 `accounts.json`（见 [`store`](store.py)），`NIFE_REMOTE_AUTH_DB` 可以换位置。

# 设备连接（`/auth/ws`）

每台设备启动后开一条 WebSocket 连到这里（凭证走 `Authorization: Bearer <token>` 请求头；
老客户端和小程序还可以用 `?token=<登录凭证>`，但 URL 里的凭证会被反代记进 access log），
第一条消息报到：

```json
{"type": "hello", "code": "258374", "name": "MAO7", "os": "Windows 11 Home China 25H2", "proto": 2}
```

服务把它记进账号的设备列表（控制码属于哪个账号也在这一步定下来，见 `store.claim_device`）。

* **新客户端**（hello 里 `proto: 2`）：列表变了只推一条 `{"type": "changed", "reason": "hello"}`，
  客户端收到后自己走 HTTP `GET /auth/devices` 拉全量。读只有一个来源，就不会出现
  "推送的列表"和"HTTP 拉的列表"互相覆盖、设备名时有时无的问题。
* **老客户端**：仍然推完整列表
  `{"type": "devices", "devices": [{"code": "258374", "name": "MAO7", …}]}`。

设备可以发 `{"type": "ping"}` 保活（服务回 `{"type": "pong"}`）；HTTP 心跳
`POST /auth/heartbeat` 也能带 `name` / `os`，这样即使 WebSocket 没连上，设备名也能保持新鲜。

文件传输也走这条连接（服务只转发，不看内容）：

```json
{"type": "fs-open",  "to": "951404", "use": 1}          → {"type": "fs-opened", "use": 1, "id": 7}
                                                        → 对端 {"type": "fs-call", "id": 7, "from": "258374"}
{"type": "fs-send",  "id": 7, "data": {...}}            → 对端 {"type": "fs-data", "id": 7, "data": {...}}
{"type": "fs-close", "id": 7}                           → 对端 {"type": "fs-gone", "id": 7, "reason": "closed"}
```

`to` 不在这个账号里、或者不在线时回 `{"type": "fs-error", "use": 1, "code": "peerOffline"}`。
一方掉线时它的隧道全部拆掉，对面收到 `fs-gone`（`reason` 是 `peerGone`）。
报到的控制码属于别的账号时回 `{"type": "error", "code": "device_taken", ...}`，那条连接仍然留着（可以再报别的码）。
"""

from __future__ import annotations

import asyncio
import base64
import hmac
import json
import time
import logging
from contextlib import asynccontextmanager
from typing import Any
from urllib.parse import quote

import httpx
from fastapi import Depends, FastAPI, Header, Request, Response, WebSocket, WebSocketDisconnect
from fastapi.responses import HTMLResponse, JSONResponse
from pydantic import BaseModel, Field
from starlette.concurrency import run_in_threadpool

from . import admin
from . import settings as settings_mod
from . import launch
from .presence import HUB
from .qrlogin import QrError, QrStore, Ticket
from .store import AccountStore, StoreError, User, normalize_codes, normalize_key
from .wechat import WeChatError, code_to_session, mini_program_code

VERSION = "0.0.5"
logger = logging.getLogger("nife-remote-auth")
LOGIN_FAIL_WINDOW = 60
LOGIN_FAIL_LIMIT = 10
# 心跳这类高频改动隔多久合并落一次盘（见 store.mark_dirty）
PRESENCE_FLUSH_SECONDS = 5
# WebSocket 一帧的上限：文件传输一块 512KB（base64 后约 700KB）、端口转发一块 32KB，
# 4MB 给足了余量；再大就当作异常客户端关掉连接，不给它把内存吃光的机会
FS_MAX_MESSAGE = 4 * 1024 * 1024

settings = settings_mod.load()
store = AccountStore(
    settings.db_path,
    rounds=settings.rounds,
    token_ttl=settings.token_ttl,
    max_users=settings.max_users,
)
# 扫码登录的票据只在内存里（账号服务只有一个 worker，进程重启后重新扫码即可）
QR = QrStore(settings.qr_ttl, settings.qr_per_minute)
# 管理后台的登录态（内存里，见 app/admin.py）
ADMIN = admin.AdminSessions()


async def _flush_loop(stopping: asyncio.Event) -> None:
    """每隔几秒把心跳记账的改动合并落一次盘（见 `store.mark_dirty`）。

    以前是每台设备每 30 秒就把整个 `accounts.json` 重写一遍 + fsync，还握着全局锁；
    设备一多，所有 HTTP 请求都在排队等落盘。现在最多每 `PRESENCE_FLUSH_SECONDS` 秒写一次。
    进程退出前在 `lifespan` 里再写一次，最多丢几秒的在线状态（下次心跳就补上了）。
    """
    while not stopping.is_set():
        try:
            await asyncio.wait_for(stopping.wait(), timeout=PRESENCE_FLUSH_SECONDS)
        except asyncio.TimeoutError:
            pass
        try:
            await run_in_threadpool(store.flush)
        except Exception:  # pragma: no cover - 写盘失败不该把服务弄挂
            logger.exception("can't flush the account store")

def seed_default_account() -> None:
    """服务器上一个账号都没有时建一个默认账号（`niferemote`/`niferemote`），方便第一次登录。

    建完之后请马上用 `POST /auth/password` 改密码；`NIFE_REMOTE_AUTH_DEFAULT_USER=` （设成空）可以关掉这个行为。
    """
    if store.user_count > 0:
        return
    if not settings.default_user:
        return
    try:
        user, _token = store.register(settings.default_user, settings.default_password)
        logger.warning(
            "created the default account %r with the password from NIFE_REMOTE_AUTH_DEFAULT_PASSWORD; "
            "sign in and change it right away",
            user.name,
        )
    except StoreError as e:
        logger.warning("can't create the default account: %s", e.message)


@asynccontextmanager
async def lifespan(_app: FastAPI):
    seed_default_account()
    if settings.wechat_mock:
        logger.warning(
            "WeChat sign-in is in MOCK mode (appid=%r): wx.login codes are not sent to WeChat and "
            "openid is derived locally. Set NIFE_REMOTE_AUTH_WX_APPID, NIFE_REMOTE_AUTH_WX_SECRET "
            "and NIFE_REMOTE_AUTH_WX_MOCK=0 for real sign-in.",
            settings.wechat_appid,
        )
    if settings.web_url and not settings.launch_secret:
        logger.warning(
            "NIFE_REMOTE_LAUNCH_SECRET is not set: mobile control links are unsigned; "
            "only use this when the web console itself has no password"
        )
    # 心跳只把在线状态记在内存里，这里每隔几秒合并落一次盘（写文件在线程池里做，不堵事件循环）
    stopping = asyncio.Event()
    flusher = asyncio.create_task(_flush_loop(stopping))
    try:
        yield
    finally:
        stopping.set()
        try:
            await flusher
        except Exception:  # pragma: no cover
            pass
        await run_in_threadpool(store.flush)


app = FastAPI(
    title="Nife Remote accounts",
    version=VERSION,
    description="账号和账号下的设备列表。和中转服务器（QUIC，见 server/core）互不影响，可以单独部署。",
    lifespan=lifespan,
)

# 来源 IP → (窗口开始的时刻, 失败次数)
_failures: dict[str, tuple[float, int]] = {}


class Credentials(BaseModel):
    name: str = Field(..., description="账号名，2–20 个字符")
    password: str = Field(..., description="密码，6–128 个字符")


class PasswordChange(BaseModel):
    # 微信账号没有旧密码，传空字符串（或不传）就是设第一个密码
    old_password: str = Field("", description="现在的密码；微信账号留空")
    new_password: str = Field(..., description="新密码，6–128 个字符")


class DeviceAdd(BaseModel):
    """登记一台设备（只动这一台）"""

    code: str = Field(..., description="设备ID（6 位数字）")
    key: str = Field("", description="这台设备的控制台公钥")


class DevicePatch(BaseModel):
    """改一台设备：不传的字段不动"""

    key: str | None = Field(None, description="控制台公钥")
    name: str | None = Field(None, description="设备名")
    os: str | None = Field(None, description="系统")


class Heartbeat(BaseModel):
    code: str = Field(..., description="这台设备的控制码（6 位数字）")
    # 带上名字 / 系统就顺便更新：以前名字只有设备的 WebSocket 报到时才写，
    # 于是"改了计算机名不重启就永远不更新"、"WebSocket 断了名字一直是旧的"
    name: str = Field("", description="设备名")
    os: str = Field("", description="系统")


class WxLogin(BaseModel):
    code: str = Field(..., description="wx.login() 拿到的一次性 code")
    nickname: str = Field("", description="微信昵称（只用于显示）")


class QrCreate(BaseModel):
    """申请小程序码时桌面端可以带上自己的名字，手机上确认时显示"确认在 MAO7 上登录"。"""

    name: str = Field("", description="申请登录的这台电脑的名字")


class QrScan(BaseModel):
    """扫到码时不需要身份；带上 code 只是为了让服务端在确认前不额外信任它（目前不解析）"""

    code: str = Field("", description="可选的 wx.login code")
    nickname: str = Field("", description="微信昵称（只用于显示）")


class QrConfirm(BaseModel):
    code: str = Field(..., description="wx.login() 拿到的一次性 code（每次确认都要新的）")
    nickname: str = Field("", description="微信昵称（只用于显示）")


class WebLaunch(BaseModel):
    code: str = Field(..., description="要控制的 6 位设备ID（属于当前账号）")


def error(status: int, code: str, message: str) -> JSONResponse:
    return JSONResponse(status_code=status, content={"error": {"code": code, "message": message}})


def _fail_key(request: Request) -> str:
    return request.client.host if request.client else "?"


def _too_many(request: Request) -> bool:
    key = _fail_key(request)
    now = time.time()
    start, count = _failures.get(key, (now, 0))
    if now - start > LOGIN_FAIL_WINDOW:
        _failures.pop(key, None)
        return False
    return count >= LOGIN_FAIL_LIMIT


def _note_failure(request: Request) -> None:
    key = _fail_key(request)
    now = time.time()
    start, count = _failures.get(key, (now, 0))
    if now - start > LOGIN_FAIL_WINDOW:
        _failures[key] = (now, 1)
    else:
        _failures[key] = (start, count + 1)


def _bearer(authorization: str | None) -> str:
    if not authorization or not authorization.lower().startswith("bearer "):
        raise StoreError("bad_token", "missing login token")
    return authorization[7:].strip()


def current_user(authorization: str | None = Header(default=None)) -> User:
    return store.user_for_token(_bearer(authorization))


def _session(user: User, token: str) -> dict[str, Any]:
    return {"token": token, "user": user.public()}


@app.exception_handler(StoreError)
async def store_error_handler(request: Request, exc: StoreError) -> JSONResponse:
    """账号层面的错误 → 统一的 `{"error": {...}}` + 对应的状态码"""
    status = {
        "bad_token": 401,
        "wrong_password": 401,
        "no_such_user": 404,
        "name_taken": 400,
        "bad_name": 400,
        "bad_password": 400,
        "too_many_users": 400,
        "closed": 403,
        "too_many_attempts": 429,
        "no_password": 400,
        "bad_openid": 400,
        "web_not_configured": 503,
        "device_not_in_account": 403,
        "device_taken": 409,
        "bad_device": 400,
        "device_not_found": 404,
        "admin_disabled": 403,
    }.get(exc.code, 400)
    return error(status, exc.code, exc.message)


@app.exception_handler(QrError)
async def qr_error_handler(request: Request, exc: QrError) -> JSONResponse:
    return error(exc.status, exc.code, exc.message)


@app.exception_handler(WeChatError)
async def wechat_error_handler(request: Request, exc: WeChatError) -> JSONResponse:
    return error(exc.status, exc.code, exc.message)


@app.get("/relay")
def relay() -> dict[str, Any]:
    """中转服务器在哪：客户端只需要填账号服务地址，中转服务器的地址和指纹由这里分配。

    `address` 就是 `NIFE_REMOTE_AUTH_RELAY_HOST` 的原样内容（`auth.naig.us`、
    `192.11.11.11:4433` 都行），服务不拆分、不补端口，客户端照着连。

    以后要做"不同账号走不同路径 / 多线路 / 灰度"，改这里和 `settings` 就够了，客户端不用改。
    """
    return {
        "relay": {
            "address": settings.relay_address,
            "fingerprint": settings.relay_fingerprint,
        }
    }


# 这个服务支持的功能（部署之后用 `curl /health` 一眼看出跑的是不是新版）
FEATURES = ["devices", "fs", "qrLogin", "wechat", "webLaunch", "miniProgramCode"]


@app.get("/health")
def health() -> dict[str, Any]:
    return {
        "ok": True,
        "version": VERSION,
        "users": store.user_count,
        "registration": settings.registration,
        "relay": settings.relay_address or None,
        # `fs` = 支持设备之间的文件传输转发（见 presence.py）；降级部署时这里会少一项
        "features": FEATURES,
        # AppID 是公开信息（小程序包里就有）；AppSecret 永远不出现在响应里
        "wechat": {
            "appid": settings.wechat_appid,
            "mock": settings.wechat_mock,
            "configured": settings.wechat_configured,
            "codePage": settings.wx_code_page,
            "codeEnv": settings.wx_code_env,
        },
        # 手机控制：网页控制台的地址（空 = 没配置）。密钥永远不出现在响应里
        "web": settings.web_url or None,
        "webLaunchSigned": bool(settings.launch_secret),
    }


@app.post("/auth/register")
def register(body: Credentials, request: Request):
    if not settings.registration_open:
        raise StoreError("closed", "registration is closed on this server")
    if _too_many(request):
        raise StoreError("too_many_attempts", "too many attempts, try again in a minute")
    try:
        user, token = store.register(body.name, body.password)
    except StoreError as e:
        _note_failure(request)
        raise e
    return _session(user, token.token)


@app.post("/auth/login")
def login(body: Credentials, request: Request):
    if _too_many(request):
        raise StoreError("too_many_attempts", "too many attempts, try again in a minute")
    try:
        user, token = store.login(body.name, body.password)
    except StoreError as e:
        _note_failure(request)
        raise e
    return _session(user, token.token)


@app.post("/auth/wx/login")
async def wechat_login(body: WxLogin, request: Request):
    """小程序直接登录：`wx.login()` 的 code 换 openid → 找/建账号 → 发凭证。

    手机端拿到 token 后同样可以调 `/auth/devices`、`/auth/ws`（比如在手机上管理 / 查看设备）。
    """
    if _too_many(request):
        raise StoreError("too_many_attempts", "too many attempts, try again in a minute")
    try:
        session = await code_to_session(
            body.code,
            appid=settings.wechat_appid,
            secret=settings.wechat_secret,
            mock=settings.wechat_mock,
        )
    except WeChatError:
        _note_failure(request)
        raise
    user, token = store.login_wechat(session.openid, session.unionid, body.nickname)
    return _session(user, token.token)


# ── 扫码登录 ──

def _qr_content(ticket: str) -> str:
    """旧二维码里放什么：配了公网地址就是网页地址，否则用自定义 scheme（只给旧客户端兜底）"""
    if settings.public_url:
        return f"{settings.public_url}/auth/qr/{ticket}"
    return f"niferemote://login/{ticket}"


def _qr_payload(ticket: Ticket, image: str = "", image_error: str = "") -> dict[str, Any]:
    payload: dict[str, Any] = {
        "ticket": ticket.ticket,
        "content": _qr_content(ticket.ticket),
        "image": image,
        "expiresAt": int(ticket.expires_at),
        "ttl": max(0, int(ticket.expires_at - time.time())),
        "mock": settings.wechat_mock,
    }
    if image_error:
        payload["imageError"] = image_error
    return payload


@app.post("/auth/qr")
async def create_qr(request: Request, body: QrCreate | None = None):
    """桌面端申请一个小程序码登录票据：生成微信小程序码，然后轮询 `GET /auth/qr/<ticket>`。"""
    source = _fail_key(request)
    ticket = QR.create(source, (body.name if body else "")[:64])
    if settings.wechat_mock:
        return _qr_payload(ticket, image_error="wx_mock")
    try:
        code = await mini_program_code(
            ticket.ticket,
            appid=settings.wechat_appid,
            secret=settings.wechat_secret,
            page=settings.wx_code_page,
            env_version=settings.wx_code_env,
            check_path=settings.wx_code_check_path,
            width=settings.wx_code_width,
        )
    except WeChatError as exc:
        # 小程序还没发布 / 微信临时故障：不把登录接口整体弄挂，保留 content 给旧客户端兜底。
        logger.warning("can't create mini program code for QR ticket: %s (%s)", exc.code, exc.message)
        return _qr_payload(ticket, image_error=exc.code)
    image = f"data:{code.content_type};base64,{base64.b64encode(code.image).decode('ascii')}"
    return _qr_payload(ticket, image=image)


@app.get("/auth/qr/{ticket}")
def poll_qr(ticket: str, response: Response):
    """桌面端轮询：pending（等扫码）→ scanned（已扫，等手机确认）→ confirmed（带 token）。"""
    # confirmed 时会带登录凭证：中间缓存不要存这个响应
    response.headers["Cache-Control"] = "no-store"
    return QR.snapshot(ticket)


@app.post("/auth/qr/{ticket}/scan")
def scan_qr(ticket: str, body: QrScan | None = None):
    """小程序码打开后调一下：桌面端就能显示"已扫码，请在手机上确认"。"""
    del body  # 身份留到 confirm 时用 code 换，这里只改状态
    return QR.scan(ticket)


@app.post("/auth/qr/{ticket}/confirm")
async def confirm_qr(ticket: str, body: QrConfirm, request: Request, response: Response):
    """小程序确认登录：code 换 openid → 找/建微信账号 → 票据置为 confirmed。

    同一个 openid 的账号是同一个：设备报到时控制码就绑在它下面（见 `store.claim_device`）。
    返回的 token 给小程序自己用；桌面端从轮询里取同一张票据的 token。
    """
    response.headers["Cache-Control"] = "no-store"
    if _too_many(request):
        raise StoreError("too_many_attempts", "too many attempts, try again in a minute")
    QR.begin_confirm(ticket)
    try:
        session = await code_to_session(
            body.code,
            appid=settings.wechat_appid,
            secret=settings.wechat_secret,
            mock=settings.wechat_mock,
        )
        user, token = store.login_wechat(session.openid, session.unionid, body.nickname)
    except (WeChatError, StoreError):
        QR.abort_confirm(ticket)
        _note_failure(request)
        raise
    result = QR.finish_confirm(ticket, user.public(), token.token)
    return {"ok": True, **result}


@app.post("/auth/qr/{ticket}/cancel")
def cancel_qr(ticket: str):
    """放弃这次登录（小程序点"取消"，或桌面端关掉登录窗口）。"""
    return QR.cancel(ticket)


async def _web_controller_key() -> str:
    """读取网页控制台公开的控制端公钥（`GET {web}/controller-key`）。

    这是公开信息，不是密钥；拿不到就照常返回启动链接，只是这次仍可能需要配对码。
    """
    if not settings.web_url:
        return ""
    try:
        async with httpx.AsyncClient(timeout=3.0) as client:
            resp = await client.get(f"{settings.web_url}/controller-key")
        if resp.status_code != 200:
            logger.warning("web console returned HTTP %s for /controller-key", resp.status_code)
            return ""
        data = resp.json()
        key = normalize_key(str(data.get("key") or "")) if isinstance(data, dict) else ""
        if not key:
            logger.warning("web console returned an invalid controller key")
        return key
    except Exception as exc:  # 网络 / JSON 错误都只是少一次自动信任
        logger.warning("can't read the web console controller key: %s", exc)
        return ""


@app.post("/auth/web/launch")
async def web_launch(body: WebLaunch, user: User = Depends(current_user)):
    """给手机一个打开网页控制台的启动链接（小程序 web-view 用）。

    只允许打开当前账号下的设备。配了 `NIFE_REMOTE_LAUNCH_SECRET` 时链接里是短期、一次性的
    HMAC 令牌（网页控制台验证后自动连到 `code`）；没配时直接返回 `?session=` 链接，
    适合网页控制台本身没有密码的部署。

    发链接前会读取网页控制台的公开控制端公钥，登记到这个账号并推给在线设备：这样同账号的
    桌面被控端会信任网页控制台，手机首次控制也不用输配对码。
    """
    if not settings.web_url:
        raise StoreError(
            "web_not_configured",
            "the mobile console isn't configured on this server (set NIFE_REMOTE_AUTH_WEB_URL)",
        )
    codes = normalize_codes([body.code])
    if not codes:
        raise StoreError("bad_device", "device code must be 6 digits")
    code = codes[0]
    if code not in user.devices:
        raise StoreError("device_not_in_account", "that device isn't in this account")

    web_key = await _web_controller_key()
    if web_key:
        try:
            updated = store.trust_controller(user, web_key)
            await HUB.broadcast(
                user.id,
                {"type": "controllers", "controllers": updated.controllers},
            )
        except StoreError as exc:
            logger.warning("can't trust the web controller: %s", exc.message)

    if settings.launch_secret:
        token, expires_at = launch.issue(
            settings.launch_secret, user.id, code, settings.launch_ttl
        )
        url = f"{settings.web_url}/launch?token={quote(token)}&code={code}"
        return {"url": url, "expiresAt": expires_at, "signed": True}

    # 没配共享密钥：网页控制台没设访问密码时也能直接用。
    session = json.dumps(
        {
            "code": code,
            "display": None,
            "settings": launch.MOBILE_SETTINGS,
            "pairing": None,
        },
        separators=(",", ":"),
    )
    expires_at = int(time.time()) + settings.launch_ttl
    url = f"{settings.web_url}/mobile.html?session={quote(session)}&mobile=1"
    return {"url": url, "expiresAt": expires_at, "signed": False}


@app.post("/auth/logout")
def logout(authorization: str | None = Header(default=None)):
    token = _bearer(authorization)
    store.user_for_token(token)  # 凭证不对就不要假装成功
    store.logout(token)
    return {"ok": True}


@app.get("/auth/me")
def me(user: User = Depends(current_user)):
    return {"user": user.public()}


@app.post("/auth/password")
def change_password(body: PasswordChange, user: User = Depends(current_user)):
    store.change_password(user, body.old_password, body.new_password)
    # 改完所有凭证都作废了，这里重新发一个给当前设备；
    # 同时返回更新后的账号（微信账号第一次设密码后 hasPassword / wechat 标志会变）
    fresh, token = store.login(user.name, body.new_password)
    return {"ok": True, "token": token.token, "user": fresh.public()}


def devices_payload(user: User) -> dict[str, Any]:
    """账号下的设备列表（HTTP 和 WebSocket 用同一份）：在线状态来自设备连接（见 presence）"""
    online = HUB.online(user.id)
    devices = []
    for entry in user.device_entries():
        devices.append({**entry, "online": entry["online"] or entry["code"] in online})
    return {"type": "devices", "devices": devices}


def _as_int(value: object, default: int = 0) -> int:
    """客户端发来的数字字段：不合法就用默认值，不为一个怪字段把整条连接关掉"""
    try:
        return int(value)  # type: ignore[arg-type]
    except (TypeError, ValueError):
        return default


def _ws_token(ws: WebSocket) -> str:
    """WS 的凭证：优先 `Authorization: Bearer <token>`，退回 `?token=`（老客户端 / 小程序）。

    放在 URL 里会被 nginx、反代原样记进 access log，所以新客户端走请求头。
    """
    auth = ws.headers.get("authorization") or ""
    if auth.lower().startswith("bearer "):
        return auth[7:].strip()
    return (ws.query_params.get("token") or "").strip()


async def _receive_json(ws: WebSocket) -> tuple[dict[str, Any], int] | None:
    """收一帧 JSON，顺便告诉调用方它有多大（隧道限速按字节算）。

    返回 `None` = 帧太大（调用方关掉连接）；`({}, 长度)` = 不是 JSON / 不是对象（忽略）。
    以前直接 `receive_json()`，一帧几十 MB 也会先完整读进内存再解析。
    """
    message = await ws.receive()
    if message.get("type") == "websocket.disconnect":
        raise WebSocketDisconnect()
    text = message.get("text")
    if text is None:
        return {}, 0
    size = len(text)
    if size > FS_MAX_MESSAGE:
        return None
    try:
        value = json.loads(text)
    except ValueError:
        return {}, size
    return (value if isinstance(value, dict) else {}), size


async def notify(user_id: str, reason: str) -> None:
    """设备列表变了。

    老客户端（hello 里没带 `proto: 2`）收全量列表；新客户端只收一条 `{"type": "changed"}`，
    自己走 HTTP `GET /auth/devices` 拉全量。读只有一个来源，就不会出现"推送的列表"和
    "HTTP 拉的列表"互相覆盖、设备名时有时无的问题；推送也从 O(设备数) 降到一条短消息。
    """
    user = store.user_by_id(user_id)
    if user is None:
        return
    conns = HUB.conns(user_id)
    legacy = [c for c in conns if c.proto < 2]
    modern = [c for c in conns if c.proto >= 2]
    if legacy:
        snapshot = devices_payload(user)
        await asyncio.gather(*(c.send(snapshot) for c in legacy))
    if modern:
        await asyncio.gather(*(c.send({"type": "changed", "reason": reason}) for c in modern))


@app.websocket("/auth/ws")
async def device_socket(ws: WebSocket):
    """设备的常连接：报到、上下线推送（见模块说明的"设备连接"）"""
    try:
        user = store.user_for_token(_ws_token(ws))
    except StoreError as e:
        await ws.close(code=4401, reason=e.code)
        return
    await ws.accept()
    conn = await HUB.join(user.id, ws)
    try:
        # 连上先给一份全量：老客户端之后就只靠推送，新客户端拿到也会自己去 HTTP 拉
        await ws.send_json(devices_payload(user))
        while True:
            received = await _receive_json(ws)
            if received is None:
                await ws.close(code=4413, reason="message too large")
                return
            raw, size = received
            kind = raw.get("type") if isinstance(raw, dict) else None
            if kind == "hello":
                code = str(raw.get("code") or "")
                name = str(raw.get("name") or "")
                os_name = str(raw.get("os") or "")
                try:
                    user = store.claim_device(user, code, name, os_name)
                except StoreError as e:
                    await ws.send_json({"type": "error", "code": e.code, "message": e.message})
                    continue
                conn.codes.add(code.zfill(6))
                # 新客户端（proto >= 2）之后只收"列表变了"，自己去 HTTP 拉全量
                conn.proto = 2 if _as_int(raw.get("proto"), 1) >= 2 else 1
                await notify(user.id, "hello")
            elif kind == "ping":
                await ws.send_json({"type": "pong"})
            elif kind in ("fs-open", "fs-send", "fs-close"):
                # 账号服务不是数据面：限帧长（上面）+ 限字节速率 + 限隧道数（presence.py），
                # 一台失控的设备不能把它吃光
                if not conn.take_fs_slot(size):
                    await conn.send(
                        {
                            "type": "fs-error",
                            "use": _as_int(raw.get("use")),
                            "code": "tooFast",
                        }
                    )
                    continue
                if kind == "fs-open":
                    # 和同账号的另一台设备传文件：服务只转发，内容不解析（见 presence.py）
                    await HUB.open_tunnel(
                        conn, str(raw.get("to") or "").zfill(6), _as_int(raw.get("use"))
                    )
                elif kind == "fs-send":
                    await HUB.relay(conn, _as_int(raw.get("id")), raw.get("data"))
                else:
                    await HUB.close_tunnel(conn, _as_int(raw.get("id")))
            elif kind == "bye":
                conn.codes.clear()
                await notify(user.id, "bye")
    except (WebSocketDisconnect, RuntimeError, ValueError):
        pass
    finally:
        await HUB.leave(conn)
        await notify(user.id, "leave")


@app.get("/auth/devices")
def get_devices(user: User = Depends(current_user)):
    return devices_payload(user)


@app.post("/auth/devices")
def add_device(body: DeviceAdd, user: User = Depends(current_user)):
    """登记一台设备：只动这一台，不会把账号里其它设备冲掉。"""
    updated = store.add_device(user, body.code, body.key)
    return devices_payload(updated)


@app.patch("/auth/devices/{code}")
def patch_device(code: str, body: DevicePatch, user: User = Depends(current_user)):
    """改一台设备的公钥 / 名字 / 系统（不传的字段不动）。"""
    updated = store.update_device(user, code, key=body.key, name=body.name, os_name=body.os)
    return devices_payload(updated)


@app.delete("/auth/devices/{code}")
def delete_device(code: str, user: User = Depends(current_user)):
    """把一台设备移出账号（它下次登录还会自己登记回来）。"""
    updated = store.remove_device(user, code)
    return devices_payload(updated)


@app.post("/auth/heartbeat")
def heartbeat(body: Heartbeat, user: User = Depends(current_user)):
    """设备报到（每 30 秒一次）：其它设备据此看到它在线；带上了名字就顺便更新名字。"""
    store.heartbeat(user, body.code, name=body.name, os_name=body.os)
    return devices_payload(user)


# ───────────────────────── 管理后台（/admin） ─────────────────────────

def _admin_session(x_admin_token: str | None = Header(default=None)) -> None:
    """后台的登录态检查：没配密码就是功能关闭；登录态不对是 401"""
    if not settings.admin_password:
        raise StoreError("admin_disabled", "the admin dashboard is not configured on this server")
    if not ADMIN.check(x_admin_token):
        raise StoreError("bad_token", "the admin session is no longer valid, sign in again")


class AdminLogin(BaseModel):
    password: str = Field(..., description="管理后台密码（NIFE_REMOTE_AUTH_ADMIN_PASSWORD）")


@app.post("/admin/login")
def admin_login(body: AdminLogin, request: Request):
    if not settings.admin_password:
        raise StoreError("admin_disabled", "the admin dashboard is not configured on this server")
    if _too_many(request):
        raise StoreError("too_many_attempts", "too many attempts, try again in a minute")
    if not hmac.compare_digest(body.password or "", settings.admin_password):
        _note_failure(request)
        raise StoreError("wrong_password", "wrong admin password")
    return {"token": ADMIN.issue(), "expiresIn": admin.ADMIN_TTL}


@app.post("/admin/logout")
def admin_logout(x_admin_token: str | None = Header(default=None)):
    ADMIN.revoke(x_admin_token)
    return {"ok": True}


@app.get("/admin/api/overview")
def admin_overview(_: None = Depends(_admin_session)):
    devices = store.list_devices()
    return {
        "users": store.user_count,
        "devices": len(devices),
        "online": sum(1 for d in devices if d["online"]),
        "relay": settings.relay_address or None,
        "fingerprint": settings.relay_fingerprint or None,
        "registration": settings.registration,
        "wechat": {"configured": settings.wechat_configured, "mock": settings.wechat_mock},
    }


@app.get("/admin/api/accounts")
def admin_accounts(_: None = Depends(_admin_session)):
    """所有账号（只给界面看的字段：盐和摘要 never 出去）"""
    return {
        "accounts": [
            {
                "id": u.id,
                "name": u.name,
                "nickname": u.nickname or None,
                "wechat": bool(u.openid),
                "hasPassword": u.has_password,
                "deviceCount": len(u.devices),
                "createdAt": u.created_at,
            }
            for u in store.list_users()
        ]
    }


@app.get("/admin/api/devices")
def admin_devices(_: None = Depends(_admin_session)):
    return {"devices": store.list_devices()}


class AdminBind(BaseModel):
    code: str = Field(..., description="设备控制码（6 位）")
    accountId: str = Field(..., description="要绑到的账号 id")


@app.post("/admin/api/bind")
async def admin_bind(body: AdminBind, _: None = Depends(_admin_session)):
    """手动指定绑定：把控制码绑到指定账号（原来属于别的账号就先从那边摘掉）。"""
    target, old_id = store.admin_bind(body.accountId, body.code)
    # 新旧两个账号的客户端下次连上来都刷新设备列表（推送见 notify）
    if old_id and old_id != target.id:
        await notify(old_id, "admin_bind")
    await notify(target.id, "admin_bind")
    return {"ok": True}


class AdminUnbind(BaseModel):
    code: str = Field(..., description="设备控制码（6 位）")


@app.post("/admin/api/unbind")
async def admin_unbind(body: AdminUnbind, _: None = Depends(_admin_session)):
    owner = store.admin_unbind(body.code)
    if owner is not None:
        await notify(owner.id, "admin_unbind")
    return {"ok": True}


@app.get("/admin", include_in_schema=False)
def admin_page():
    if not settings.admin_password:
        raise StoreError("admin_disabled", "the admin dashboard is not configured on this server")
    return HTMLResponse(admin.page_html())
