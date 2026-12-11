"""扫码登录的一次性票据（进程内，不落盘）。

流程（两端配合）：

1. 桌面端 `POST /auth/qr` 拿到 `ticket`，服务端用微信 `getwxacodeunlimit` 生成小程序码，桌面端轮询 `GET /auth/qr/<ticket>`；
2. 微信扫码直接打开小程序 `pages/scan/scan`，页面调 `POST /auth/qr/<ticket>/scan`（桌面端看到"已扫码"）；
3. 用户点确认，小程序 `wx.login()` 拿新 code，`POST /auth/qr/<ticket>/confirm {code}`：
   服务端换 openid → 找到/创建微信账号 → 发登录凭证 → 票据变成 `confirmed`；
4. 桌面端下一次轮询拿到 `token`，之后用 `Bearer <token>` 调 `/auth/devices`、连 `/auth/ws`，
   设备报到就把控制码绑到**这个 openid 对应的账号**上（见 `store.claim_device`）。

票据本身不落盘：账号服务只有一个 worker（见 Dockerfile），进程重启后没扫完的二维码直接失效，
客户端重新申请一个即可。票据是 32 字节随机串，有效期默认 120 秒，一次登录只能成功确认一次。
"""

from __future__ import annotations

import threading
import time
from dataclasses import dataclass
from typing import Any

from . import security

PENDING = "pending"
SCANNED = "scanned"
CONFIRMED = "confirmed"
CANCELED = "canceled"
EXPIRED = "expired"

# 微信小程序码的 scene 最多 32 个字符：登录票据直接用 32 个 base64url 字符（192 位随机）
TICKET_CHARS = 32

# 过期后再留一会儿，让桌面端能明确看到 `expired` / `canceled`，而不是突然 404
EXPIRED_GRACE = 60
# 确认成功后至少再留这么久给桌面端取走凭证（网络慢、轮询间隔大也来得及）
DELIVERY_GRACE = 60
# 进程内最多同时存在多少张票据（防止有人狂刷占内存）
MAX_OPEN = 4096


class QrError(Exception):
    """扫码票据层面的错误（不存在、过期、已用过、太频繁…）"""

    def __init__(self, code: str, message: str, status: int = 400) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.status = status


@dataclass
class Ticket:
    ticket: str
    created_at: float
    expires_at: float
    # 申请小程序码的电脑名字（桌面端传的）：手机上确认时显示，防止扫错机器
    client: str = ""
    state: str = PENDING
    scanned_at: float = 0.0
    # 已经有人在确认（换 openid 的请求在路上）：防止连点两次发出两个凭证
    confirming: bool = False
    token: str = ""
    user: dict[str, Any] | None = None


class QrStore:
    """票据表 + 按来源 IP 的申请频率限制。所有方法都是线程安全的短临界区。"""

    def __init__(self, ttl: int, per_minute: int) -> None:
        self.ttl = ttl
        self.per_minute = per_minute
        self._lock = threading.RLock()
        self._tickets: dict[str, Ticket] = {}
        # IP → 最近一分钟申请票据的时刻
        self._creates: dict[str, list[float]] = {}

    # ── 内部 ──

    def _sweep(self, now: float) -> None:
        for key, t in list(self._tickets.items()):
            if t.confirming:
                continue
            if now >= t.expires_at + EXPIRED_GRACE:
                self._tickets.pop(key, None)
        for key, times in list(self._creates.items()):
            recent = [stamp for stamp in times if now - stamp < 60]
            if recent:
                self._creates[key] = recent
            else:
                self._creates.pop(key, None)

    def _get(self, ticket: str) -> Ticket:
        t = self._tickets.get(ticket)
        if t is None:
            raise QrError("qr_not_found", "this QR code is not valid any more, request a new one", 404)
        return t

    def _check_live(self, t: Ticket, now: float) -> None:
        if now >= t.expires_at:
            raise QrError("qr_expired", "this QR code has expired, request a new one", 410)
        if t.state == CONFIRMED:
            raise QrError("qr_used", "this QR code has already been used", 409)
        if t.state == CANCELED:
            raise QrError("qr_canceled", "this QR code was canceled", 409)

    @staticmethod
    def _payload(t: Ticket, now: float) -> dict[str, Any]:
        state = t.state
        if now >= t.expires_at and state not in (CONFIRMED, CANCELED):
            state = EXPIRED
        payload: dict[str, Any] = {
            "state": state,
            "expiresAt": int(t.expires_at),
            "ttl": max(0, int(t.expires_at - now)),
        }
        if t.scanned_at:
            payload["scannedAt"] = int(t.scanned_at)
        if t.client:
            payload["client"] = t.client
        if state == CONFIRMED:
            payload["token"] = t.token
            payload["user"] = t.user
        return payload

    # ── 给路由用 ──

    def create(self, source: str, client: str = "") -> Ticket:
        """申请一张新票据。同一来源 IP 一分钟最多 `per_minute` 张。"""
        now = time.time()
        with self._lock:
            self._sweep(now)
            times = [stamp for stamp in self._creates.get(source, ()) if now - stamp < 60]
            if len(times) >= self.per_minute:
                raise QrError(
                    "too_many_tickets",
                    "too many QR codes requested, wait a minute and try again",
                    429,
                )
            times.append(now)
            self._creates[source] = times
            if len(self._tickets) >= MAX_OPEN:
                raise QrError("too_many_tickets", "too many pending QR codes on this server", 429)
            ticket = Ticket(
                ticket=security.new_token()[:TICKET_CHARS],
                created_at=now,
                expires_at=now + self.ttl,
                client=(client or "").strip()[:64],
            )
            self._tickets[ticket.ticket] = ticket
            return ticket

    def snapshot(self, ticket: str) -> dict[str, Any]:
        """桌面端轮询：当前状态；`confirmed` 时带上 token 和用户信息。"""
        now = time.time()
        with self._lock:
            self._sweep(now)
            return self._payload(self._get(ticket), now)

    def scan(self, ticket: str) -> dict[str, Any]:
        """小程序扫到了码：只标记"已扫码"，真正的身份在 confirm 时才确认。"""
        now = time.time()
        with self._lock:
            self._sweep(now)
            t = self._get(ticket)
            self._check_live(t, now)
            if t.state == PENDING:
                t.state = SCANNED
                t.scanned_at = now
            return self._payload(t, now)

    def begin_confirm(self, ticket: str) -> None:
        """占住这张票据（后面要发网络请求换 openid），先挡住并发的第二次确认。"""
        now = time.time()
        with self._lock:
            self._sweep(now)
            t = self._get(ticket)
            self._check_live(t, now)
            if t.confirming:
                raise QrError("qr_busy", "this QR code is already being confirmed", 409)
            t.confirming = True
            if t.state == PENDING:
                t.state = SCANNED
                t.scanned_at = now

    def abort_confirm(self, ticket: str) -> None:
        """换 openid 失败：把票据放回可重试的状态。"""
        with self._lock:
            t = self._tickets.get(ticket)
            if t is not None:
                t.confirming = False

    def finish_confirm(self, ticket: str, user: dict[str, Any], token: str) -> dict[str, Any]:
        """确认成功：票据变成 `confirmed`，桌面端下一次轮询就能取走 token。"""
        now = time.time()
        with self._lock:
            t = self._get(ticket)
            t.confirming = False
            t.state = CONFIRMED
            t.scanned_at = t.scanned_at or now
            t.token = token
            t.user = user
            # 换 openid 期间刚好到期：再留一会儿，别让桌面端空等
            if now >= t.expires_at:
                t.expires_at = now + DELIVERY_GRACE
            return self._payload(t, now)

    def cancel(self, ticket: str) -> dict[str, Any]:
        """小程序（或桌面端）放弃这次登录。已经确认的不撤销——凭证已经发出去了。"""
        now = time.time()
        with self._lock:
            self._sweep(now)
            t = self._get(ticket)
            if t.state == CONFIRMED:
                raise QrError("qr_used", "this QR code has already been used", 409)
            if t.confirming:
                raise QrError("qr_busy", "this QR code is being confirmed", 409)
            if t.state != CANCELED:
                if now >= t.expires_at:
                    raise QrError("qr_expired", "this QR code has expired", 410)
                t.state = CANCELED
            return self._payload(t, now)
