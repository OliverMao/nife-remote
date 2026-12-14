"""账号服务的配置：全部来自环境变量，启动时读一次。

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `NIFE_REMOTE_AUTH_DATA` | `/data` | 数据目录（`accounts.json` 放在这里） |
| `NIFE_REMOTE_AUTH_DB` | `$NIFE_REMOTE_AUTH_DATA/accounts.json` | 账号文件，可以单独指定 |
| `NIFE_REMOTE_AUTH_TOKEN_TTL` | `2592000`（30 天） | 登录凭证的有效期（秒） |
| `NIFE_REMOTE_AUTH_MAX_USERS` | `1000` | 最多多少个账号 |
| `NIFE_REMOTE_AUTH_REGISTRATION` | `open` | `open` 允许注册，`closed` 关闭注册 |
| `NIFE_REMOTE_AUTH_ROUNDS` | `200000` | 密码摘要（PBKDF2-HMAC-SHA256）的迭代次数 |
| `NIFE_REMOTE_AUTH_DEFAULT_USER` | `niferemote` | 服务器上**一个账号都没有**时自动建的账号名（设成空就不建） |
| `NIFE_REMOTE_AUTH_DEFAULT_PASSWORD` | `niferemote` | 上面那个账号的初始密码（第一次登录后请改掉） |
| `NIFE_REMOTE_AUTH_RELAY_HOST` | 空 | 中转服务器的**完整地址**，原样交给客户端（`auth.naig.us`、`192.11.11.11:4433` 都行；服务不拆分、不补端口） |
| `NIFE_REMOTE_AUTH_RELAY_FP` | 空 | 中转服务器的证书指纹（空 = 客户端首次连接时信任，会记在客户端本地） |
| `NIFE_REMOTE_AUTH_WX_APPID` | `wx0000000000000000`（占位） | 微信小程序 AppID |
| `NIFE_REMOTE_AUTH_WX_SECRET` | `mock-wechat-secret-replace-me`（占位） | 微信小程序 AppSecret，**不要提交到仓库** |
| `NIFE_REMOTE_AUTH_WX_MOCK` | 按密钥自动判断 | `1` 不请求微信、用 code 派生 openid（本机联调）；`0` 调真实的 `jscode2session`；不设（或空）时，Secret 以 `mock` 开头就当 mock |
| `NIFE_REMOTE_AUTH_QR_TTL` | `120` | 扫码登录票据的有效期（秒） |
| `NIFE_REMOTE_AUTH_QR_PER_MINUTE` | `30` | 同一来源 IP 一分钟最多申请几个扫码票据 |
| `NIFE_REMOTE_AUTH_WX_CODE_PAGE` | `pages/scan/scan` | 小程序码打开的页面（必须在已发布版本里存在） |
| `NIFE_REMOTE_AUTH_WX_CODE_ENV` | `release` | 小程序码环境：`release` / `trial` / `develop` |
| `NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH` | `1` | 是否让微信校验页面存在；发布前调试可设 `0` |
| `NIFE_REMOTE_AUTH_WX_CODE_WIDTH` | `430` | 小程序码图片宽度（280–1280） |
| `NIFE_REMOTE_AUTH_PUBLIC_URL` | 空 | 二维码内容里的服务地址（如 `https://relay.example.com`）；空 = `niferemote://login/<ticket>` |
| `NIFE_REMOTE_AUTH_WEB_URL` | 空 | 网页控制台（`client/web`）的 HTTPS 地址；设了之后小程序才能打开手机控制页 |
| `NIFE_REMOTE_LAUNCH_SECRET` | 空 | 账号服务和网页控制台共享的启动令牌密钥；空 = 不签令牌（网页控制台没密码时也能用） |
| `NIFE_REMOTE_AUTH_LAUNCH_TTL` | `120` | 手机控制启动链接的有效期（秒） |
| `NIFE_REMOTE_AUTH_ADMIN_PASSWORD` | 空 | 管理后台（`/admin`）的登录密码：能看所有账号和设备、手动改绑 / 解绑；空 = 后台关闭 |
"""

from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Settings:
    db_path: Path
    token_ttl: int
    max_users: int
    registration: str
    rounds: int
    default_user: str = "niferemote"
    default_password: str = "niferemote"
    relay_address: str = ""
    relay_fingerprint: str = ""
    wechat_appid: str = "wx0000000000000000"
    wechat_secret: str = "mock-wechat-secret-replace-me"
    wechat_mock: bool = True
    qr_ttl: int = 120
    qr_per_minute: int = 30
    wx_code_page: str = "pages/scan/scan"
    wx_code_env: str = "release"
    wx_code_check_path: bool = True
    wx_code_width: int = 430
    public_url: str = ""
    web_url: str = ""
    launch_secret: str = ""
    launch_ttl: int = 120
    admin_password: str = ""

    @property
    def registration_open(self) -> bool:
        return self.registration != "closed"

    @property
    def wechat_configured(self) -> bool:
        """真实调用微信所必需的两项都填了（mock 模式不需要）"""
        return bool(self.wechat_appid and self.wechat_secret) and not self.wechat_mock


def _int(name: str, default: int) -> int:
    raw = os.environ.get(name)
    if not raw:
        return default
    try:
        value = int(raw)
    except ValueError:
        return default
    return value if 0 < value <= 65535 else default


def _flag(name: str, default: bool) -> bool:
    raw = os.environ.get(name)
    # 没设、或者显式设成空（compose 里 `${VAR:-}` 的默认写法）都当“没设”，交给自动判断
    if raw is None or not raw.strip():
        return default
    return raw.strip().lower() not in ("0", "false", "no", "off")


def load() -> Settings:
    data = Path(os.environ.get("NIFE_REMOTE_AUTH_DATA") or "/data")
    db = os.environ.get("NIFE_REMOTE_AUTH_DB")
    # APPID / Secret 先放占位值：真实值从环境变量来，mock 模式下不会发到微信
    appid = (os.environ.get("NIFE_REMOTE_AUTH_WX_APPID") or "wx0000000000000000").strip()
    secret = (os.environ.get("NIFE_REMOTE_AUTH_WX_SECRET") or "mock-wechat-secret-replace-me").strip()
    code_page = (
        (os.environ.get("NIFE_REMOTE_AUTH_WX_CODE_PAGE") or "pages/scan/scan").strip().lstrip("/")
        or "pages/scan/scan"
    )
    code_env = (os.environ.get("NIFE_REMOTE_AUTH_WX_CODE_ENV") or "release").strip().lower()
    if code_env not in ("release", "trial", "develop"):
        code_env = "release"
    code_width = _int("NIFE_REMOTE_AUTH_WX_CODE_WIDTH", 430)
    if not 280 <= code_width <= 1280:
        code_width = 430
    return Settings(
        db_path=Path(db) if db else data / "accounts.json",
        token_ttl=_int("NIFE_REMOTE_AUTH_TOKEN_TTL", 30 * 24 * 3600),
        max_users=_int("NIFE_REMOTE_AUTH_MAX_USERS", 1000),
        registration=(os.environ.get("NIFE_REMOTE_AUTH_REGISTRATION") or "open").strip().lower(),
        rounds=_int("NIFE_REMOTE_AUTH_ROUNDS", 200_000),
        # 默认账号：没设这个环境变量就建 niferemote；显式设成空（NIFE_REMOTE_AUTH_DEFAULT_USER=）才不建
        default_user=(
            "niferemote"
            if os.environ.get("NIFE_REMOTE_AUTH_DEFAULT_USER") is None
            else (os.environ.get("NIFE_REMOTE_AUTH_DEFAULT_USER") or "").strip()
        ),
        default_password=os.environ.get("NIFE_REMOTE_AUTH_DEFAULT_PASSWORD") or "niferemote",
        relay_address=(os.environ.get("NIFE_REMOTE_AUTH_RELAY_HOST") or "").strip(),
        relay_fingerprint=(os.environ.get("NIFE_REMOTE_AUTH_RELAY_FP") or "").strip(),
        wechat_appid=appid,
        wechat_secret=secret,
        # 显式设了 NIFE_REMOTE_AUTH_WX_MOCK 就按它；没设时，密钥还是占位值就当 mock
        wechat_mock=_flag("NIFE_REMOTE_AUTH_WX_MOCK", not secret or secret.startswith("mock")),
        qr_ttl=_int("NIFE_REMOTE_AUTH_QR_TTL", 120),
        qr_per_minute=_int("NIFE_REMOTE_AUTH_QR_PER_MINUTE", 30),
        wx_code_page=code_page,
        wx_code_env=code_env,
        wx_code_check_path=_flag("NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH", True),
        wx_code_width=code_width,
        public_url=(os.environ.get("NIFE_REMOTE_AUTH_PUBLIC_URL") or "").strip().rstrip("/"),
        web_url=(os.environ.get("NIFE_REMOTE_AUTH_WEB_URL") or "").strip().rstrip("/"),
        launch_secret=(os.environ.get("NIFE_REMOTE_LAUNCH_SECRET") or "").strip(),
        launch_ttl=_int("NIFE_REMOTE_AUTH_LAUNCH_TTL", 120),
        admin_password=(os.environ.get("NIFE_REMOTE_AUTH_ADMIN_PASSWORD") or "").strip(),
    )
