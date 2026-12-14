"""管理后台（`/admin`）的会话和页面。

密码来自 `NIFE_REMOTE_AUTH_ADMIN_PASSWORD`（空 = 后台关闭，见 [`app.settings`]）。
登录成功后发一个**内存里**的随机会话令牌（之后用 `X-Admin-Token` 请求头带着）；
进程重启全部失效——后台是给人用的，重登一次就好。

会话令牌不落盘、不签名：它只用来过 [`app.main`] 里那几个后台路由的登录态检查，
泄露一个最多是别人替管理员操作后台，所以有效期给得短（[`ADMIN_TTL`]）。

页面是单文件的 [`admin.html`]（和本文件同目录；Dockerfile 整个 `app/` 目录都拷进镜像）。
"""

from __future__ import annotations

import threading
import time
from pathlib import Path

from . import security

# 登录态的有效期（秒）
ADMIN_TTL = 12 * 3600


class AdminSessions:
    """内存里的会话令牌：token -> 过期时刻（Unix 秒）"""

    def __init__(self) -> None:
        self._tokens: dict[str, int] = {}
        self._lock = threading.Lock()

    def issue(self) -> str:
        token = security.new_token()
        now = int(time.time())
        with self._lock:
            self._sweep(now)
            self._tokens[token] = now + ADMIN_TTL
        return token

    def check(self, token: str | None) -> bool:
        if not token:
            return False
        with self._lock:
            self._sweep(int(time.time()))
            return token in self._tokens

    def revoke(self, token: str | None) -> None:
        if not token:
            return
        with self._lock:
            self._tokens.pop(token, None)

    def _sweep(self, now: int) -> None:
        self._tokens = {t: e for t, e in self._tokens.items() if e > now}


def page_html() -> str:
    """后台页面的 HTML（读文件失败就让路由报错，不要在这里吞掉）"""
    return Path(__file__).with_name("admin.html").read_text(encoding="utf-8")