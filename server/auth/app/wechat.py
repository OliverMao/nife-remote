"""微信小程序登录：把 `wx.login()` 拿到的一次性 `code` 换成 openid。

真实调用（`NIFE_REMOTE_AUTH_WX_MOCK=0`）：

```
GET https://api.weixin.qq.com/sns/jscode2session
    ?appid=<AppID>&secret=<AppSecret>&js_code=<code>&grant_type=authorization_code
→ {"openid": "…", "session_key": "…", "unionid": "…"}
```

* `code` 只能用一次、几分钟就过期，所以**每次**确认（或小程序启动）都要重新 `wx.login()`。
* 这里只留 openid / unionid；`session_key` 用完就丢，不落盘（服务端不解析小程序加密数据）。
* AppID / AppSecret 目前是占位值（见 [`settings`](settings.py)）。占位状态下自动走 mock：
  openid 由 code 的 SHA-256 派生，不会发任何请求到微信，方便本机把整条链路跑通。
  mock 模式下也接受 `mock-openid:<任意字符串>` 当 code，用来模拟"同一个人 / 不同的人"。

注意：mock 出来的 openid 和真实微信的 openid 不是一回事。切到真实配置后，
老账号不会被自动认领，同一个用户会得到一个新账号（数据互不影响，只是列表里会多一个）。
上线前把一个真实 AppSecret 填进环境变量、并设 `NIFE_REMOTE_AUTH_WX_MOCK=0`。
"""

from __future__ import annotations

import asyncio
import hashlib
import time
from dataclasses import dataclass

import httpx

# 微信 jscode2session 的常见错误 → 本服务的错误码
# https://developers.weixin.qq.com/miniprogram/dev/OpenApiDoc/user-login/code2Session.html
_ERRCODES: dict[int, tuple[str, int, str]] = {
    40029: ("wx_invalid_code", 400, "the WeChat login code is invalid or has expired"),
    40163: ("wx_invalid_code", 400, "the WeChat login code has already been used"),
    45011: ("wx_rate_limited", 429, "too many WeChat login attempts, try again later"),
    40226: ("wx_risky", 403, "this WeChat login was blocked as risky"),
    -1: ("wx_unavailable", 502, "WeChat is busy, try again later"),
}


class WeChatError(Exception):
    """和微信交互失败（code 无效、微信不可用、没配置 AppID…），`status` 是建议的 HTTP 状态码"""

    def __init__(self, code: str, message: str, status: int = 502) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.status = status


@dataclass(frozen=True)
class WxSession:
    openid: str
    unionid: str = ""
    # 只在内存里传一下，见模块说明：不保存、不返回给客户端
    session_key: str = ""


def _mock_session(code: str) -> WxSession:
    """不请求微信：同一个 code 永远得到同一个 openid，`mock-openid:xxx` 可以指定身份"""
    if code.startswith("mock-openid:"):
        openid = code.split(":", 1)[1].strip()
        if not openid:
            raise WeChatError("bad_code", "mock openid is empty", 400)
    else:
        openid = "mock_" + hashlib.sha256(code.encode("utf-8")).hexdigest()[:23]
    return WxSession(openid=openid[:64])


async def code_to_session(
    code: str,
    *,
    appid: str,
    secret: str,
    mock: bool,
    api_base: str = "https://api.weixin.qq.com",
    timeout: float = 8.0,
) -> WxSession:
    """`wx.login()` 的 code → openid。失败抛 [`WeChatError`]。"""
    code = (code or "").strip()
    if not code:
        raise WeChatError("bad_code", "missing the wx.login code", 400)
    if len(code) > 512:
        raise WeChatError("bad_code", "the wx.login code is too long", 400)
    if mock:
        return _mock_session(code)
    if not appid or not secret:
        raise WeChatError(
            "wx_not_configured",
            "WeChat sign-in is not configured on this server (set NIFE_REMOTE_AUTH_WX_APPID / NIFE_REMOTE_AUTH_WX_SECRET)",
            503,
        )

    url = f"{api_base.rstrip('/')}/sns/jscode2session"
    try:
        async with httpx.AsyncClient(timeout=timeout) as client:
            resp = await client.get(
                url,
                params={
                    "appid": appid,
                    "secret": secret,
                    "js_code": code,
                    "grant_type": "authorization_code",
                },
            )
    except httpx.HTTPError as e:
        raise WeChatError("wx_unavailable", f"can't reach WeChat: {e}", 502) from e

    if resp.status_code != 200:
        raise WeChatError("wx_unavailable", f"WeChat returned HTTP {resp.status_code}", 502)
    try:
        data = resp.json()
    except ValueError as e:
        raise WeChatError("wx_unavailable", "WeChat returned a non-JSON response", 502) from e
    if not isinstance(data, dict):
        raise WeChatError("wx_unavailable", "WeChat returned an unexpected response", 502)

    errcode = 0
    try:
        errcode = int(data.get("errcode") or 0)
    except (TypeError, ValueError):
        pass
    if errcode:
        known = _ERRCODES.get(errcode)
        if known:
            code_name, status, message = known
            raise WeChatError(code_name, message, status)
        raise WeChatError(
            "wx_error",
            f"WeChat error {errcode}: {str(data.get('errmsg') or 'unknown')[:200]}",
            502,
        )

    openid = str(data.get("openid") or "").strip()
    if not openid:
        raise WeChatError("wx_unavailable", "WeChat returned no openid", 502)
    return WxSession(
        openid=openid[:64],
        unionid=str(data.get("unionid") or "").strip()[:64],
        session_key=str(data.get("session_key") or ""),
    )


# ───────────────────────── 小程序码（getwxacodeunlimit）─────────────────────────

@dataclass(frozen=True)
class MiniCode:
    """微信返回的小程序码图片（PNG/JPEG）和 MIME 类型。"""

    image: bytes
    content_type: str = "image/png"


# access_token 缓存：key 是 AppID，值 (token, 过期时刻)。单 worker 足够，避免每张登录码都换 token。
_TOKEN_LOCK = asyncio.Lock()
_TOKEN_CACHE: dict[str, tuple[str, float]] = {}
_TOKEN_SKEW = 120
_MINI_CODE_PAGE = "pages/scan/scan"


def clear_token_cache() -> None:
    """测试 / 配置切换用；生产不需要手动清。"""
    global _TOKEN_LOCK
    _TOKEN_CACHE.clear()
    _TOKEN_LOCK = asyncio.Lock()


def _wx_error_code(data: dict) -> tuple[int, str]:
    try:
        errcode = int(data.get("errcode") or 0)
    except (TypeError, ValueError):
        errcode = 0
    return errcode, str(data.get("errmsg") or "").strip()


def _token_error(errcode: int, errmsg: str) -> WeChatError:
    if errcode in (40013, 40125, 41002, 41004):
        return WeChatError("wx_credentials_invalid", f"invalid WeChat credentials: {errmsg[:160]}", 503)
    return WeChatError("wx_token_failed", f"WeChat access_token failed ({errcode}): {errmsg[:160]}", 502)


def _code_error(errcode: int, errmsg: str) -> WeChatError:
    if errcode in (40001, 42001, 40014):
        return WeChatError("wx_token_failed", f"WeChat access_token expired ({errcode}): {errmsg[:160]}", 502)
    if errcode in (40013, 40125, 41002, 41004):
        return WeChatError("wx_credentials_invalid", f"invalid WeChat credentials: {errmsg[:160]}", 503)
    if errcode == 45009:
        return WeChatError("wx_rate_limited", "WeChat API rate limit reached; try again later", 429)
    if errcode == 41030:
        return WeChatError(
            "wx_code_page_invalid",
            "the mini program page isn't available; publish the mini program first",
            502,
        )
    return WeChatError("wx_code_failed", f"WeChat mini program code failed ({errcode}): {errmsg[:160]}", 502)


async def _access_token(
    *,
    appid: str,
    secret: str,
    api_base: str,
    timeout: float,
    transport: httpx.AsyncBaseTransport | None,
    force: bool = False,
) -> str:
    if not appid or not secret:
        raise WeChatError("wx_not_configured", "WeChat AppID / AppSecret isn't configured", 503)
    key = f"{appid}\0{api_base}"
    now = time.time()
    async with _TOKEN_LOCK:
        if not force:
            cached = _TOKEN_CACHE.get(key)
            if cached and cached[1] > now:
                return cached[0]
        try:
            async with httpx.AsyncClient(timeout=timeout, transport=transport) as client:
                resp = await client.get(
                    f"{api_base.rstrip('/')}/cgi-bin/token",
                    params={
                        "grant_type": "client_credential",
                        "appid": appid,
                        "secret": secret,
                    },
                )
        except httpx.HTTPError as e:
            raise WeChatError("wx_token_failed", f"can't reach WeChat: {e}", 502) from e
        if resp.status_code != 200:
            raise WeChatError("wx_token_failed", f"WeChat returned HTTP {resp.status_code}", 502)
        try:
            data = resp.json()
        except ValueError as e:
            raise WeChatError("wx_token_failed", "WeChat returned a non-JSON token response", 502) from e
        if not isinstance(data, dict):
            raise WeChatError("wx_token_failed", "WeChat returned an unexpected token response", 502)
        errcode, errmsg = _wx_error_code(data)
        if errcode:
            raise _token_error(errcode, errmsg)
        token = str(data.get("access_token") or "").strip()
        if not token:
            raise WeChatError("wx_token_failed", "WeChat returned no access_token", 502)
        try:
            expires_in = int(data.get("expires_in") or 7200)
        except (TypeError, ValueError):
            expires_in = 7200
        _TOKEN_CACHE[key] = (token, now + max(60, expires_in - _TOKEN_SKEW))
        return token


async def mini_program_code(
    scene: str,
    *,
    appid: str,
    secret: str,
    page: str = _MINI_CODE_PAGE,
    env_version: str = "release",
    check_path: bool = True,
    width: int = 430,
    api_base: str = "https://api.weixin.qq.com",
    timeout: float = 8.0,
    transport: httpx.AsyncBaseTransport | None = None,
) -> MiniCode:
    """生成带 `scene` 的小程序码。

    `scene` 是登录票据（32 个 base64url 字符，正好是微信上限）；小程序在
    `pages/scan/scan` 的 `onLoad(options.scene)` 里拿到它，再调 `/auth/qr/<scene>/confirm`。

    `page` 必须已经在对应 `env_version`（release / trial / develop）里存在。发布前生成会
    返回 `wx_code_page_invalid`，调用方可以回退到旧的二维码内容，避免把登录整个弄挂。
    """
    scene = (scene or "").strip()
    if not scene or len(scene) > 32:
        raise WeChatError("wx_code_failed", "the mini program scene must be 1–32 characters", 400)
    page = (page or _MINI_CODE_PAGE).strip().lstrip("/")
    if not page:
        raise WeChatError("wx_code_failed", "the mini program page is empty", 400)
    env = (env_version or "release").strip().lower()
    if env not in ("release", "trial", "develop"):
        env = "release"
    width = min(max(int(width or 430), 280), 1280)

    token = await _access_token(
        appid=appid,
        secret=secret,
        api_base=api_base,
        timeout=timeout,
        transport=transport,
    )
    for attempt in (0, 1):
        try:
            async with httpx.AsyncClient(timeout=timeout, transport=transport) as client:
                resp = await client.post(
                    f"{api_base.rstrip('/')}/wxa/getwxacodeunlimit",
                    params={"access_token": token},
                    json={
                        "scene": scene,
                        "page": page,
                        "check_path": bool(check_path),
                        "env_version": env,
                        "width": width,
                        "auto_color": False,
                        "line_color": {"r": 0, "g": 0, "b": 0},
                        "is_hyaline": False,
                    },
                )
        except httpx.HTTPError as e:
            raise WeChatError("wx_code_unavailable", f"can't reach WeChat: {e}", 502) from e
        if resp.status_code != 200:
            raise WeChatError("wx_code_unavailable", f"WeChat returned HTTP {resp.status_code}", 502)
        content_type = (resp.headers.get("content-type") or "").split(";", 1)[0].strip().lower()
        body = resp.content
        # 出错时微信返回 JSON（即使 HTTP 200）；成功时是图片二进制。
        if content_type.startswith("application/json") or body[:1] == b"{":
            try:
                data = resp.json()
            except ValueError as e:
                raise WeChatError("wx_code_failed", "WeChat returned a non-JSON error", 502) from e
            if not isinstance(data, dict):
                raise WeChatError("wx_code_failed", "WeChat returned an unexpected error", 502)
            errcode, errmsg = _wx_error_code(data)
            if errcode in (40001, 42001, 40014) and attempt == 0:
                token = await _access_token(
                    appid=appid,
                    secret=secret,
                    api_base=api_base,
                    timeout=timeout,
                    transport=transport,
                    force=True,
                )
                continue
            raise _code_error(errcode, errmsg)
        if not body:
            raise WeChatError("wx_code_failed", "WeChat returned an empty mini program code", 502)
        if content_type not in ("image/png", "image/jpeg", "image/jpg"):
            content_type = "image/png"
        return MiniCode(image=body, content_type=content_type)

    raise WeChatError("wx_token_failed", "WeChat access_token refresh failed", 502)
