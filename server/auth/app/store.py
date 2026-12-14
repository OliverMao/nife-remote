"""账号存储：一个 JSON 文件（`accounts.json`），进程内一把 `asyncio.Lock` 串行化写入。

结构：

```json
{
  "version": 1,
  "users": [
    {
      "id": "u1a2b3c4",
      "name": "mao",
      "name_lower": "mao",
      "salt": "…",
      "hash": "…",
      "rounds": 200000,
      "createdAt": 1731000000,
      "devices": ["260778"],
      "openid": "o…",
      "unionid": "u…",
      "nickname": "微信昵称"
    }
  ],
  "tokens": [{ "token": "…", "userId": "u1a2b3c4", "createdAt": 1731000000, "expiresAt": 1733000000 }]
}
```

微信扫码创建的账号 `salt` / `hash` / `rounds` 是空的（没有密码）：登录只认 openid。
同一个 openid（同一个微信用户）扫码永远回到同一个账号，账号下的设备也就绑在这个微信身份上。
密码账号的 `openid` 为空，两者可以共存（微信账号以后也可以在 `/auth/password` 设置一个密码）。

为什么是 JSON 而不是数据库：账号量很小（一台服务器几十到几千个），一次读写整个文件足够快，
备份就是 `cp accounts.json`。写文件是原子的（写 `accounts.json.tmp` → `os.replace`），进程被杀不会留下半个文件。
同一时刻只有一个进程能写：多 worker 部署时要挂同一块卷并设 `NIFE_REMOTE_AUTH_WORKERS=1`（见 README）。
"""

from __future__ import annotations

import json
import os
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from . import security

VERSION = 1

# 心跳间隔 30 秒（客户端），超过这么久没消息就当作离线
ONLINE_TTL = 90


class StoreError(Exception):
    """账号层面的错误（重名、密码不对、凭证无效…），`str(e)` 直接给界面显示"""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.message = message


@dataclass
class User:
    id: str
    name: str
    salt: str
    hash: str
    rounds: int
    created_at: int
    devices: list[str] = field(default_factory=list)
    # 每台设备的控制台端到端公钥（64 位十六进制）：登录同一个账号的设备用它互相认，不用输配对码
    device_keys: dict[str, str] = field(default_factory=dict)
    # 额外的受信控制端公钥（网页控制台 / 手机页）：它们不是设备，但同账号也应该免配对
    controllers: list[str] = field(default_factory=list)
    # 每台设备最后一次心跳的时刻（控制码 -> Unix 秒）：HTTP 心跳的在线状态用它（见 ONLINE_TTL）
    device_seen: dict[str, int] = field(default_factory=dict)
    # 每台设备的说明（控制码 -> {name, os}）：界面列表里显示，随设备 WebSocket 报到或 HTTP 心跳更新
    device_info: dict[str, dict[str, str]] = field(default_factory=dict)
    # 微信身份：openid 是账号的唯一依据（一个 openid 一个账号）；密码账号为空
    openid: str = ""
    unionid: str = ""
    # 微信昵称（只用于显示，不参与登录）
    nickname: str = ""

    @property
    def has_password(self) -> bool:
        return bool(self.hash)

    def to_json(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "name_lower": self.name.lower(),
            "salt": self.salt,
            "hash": self.hash,
            "rounds": self.rounds,
            "createdAt": self.created_at,
            "devices": list(self.devices),
            "deviceKeys": dict(self.device_keys),
            "controllers": list(self.controllers),
            "deviceSeen": dict(self.device_seen),
            "deviceInfo": {c: dict(i) for c, i in self.device_info.items()},
            "openid": self.openid,
            "unionid": self.unionid,
            "nickname": self.nickname,
        }

    def public(self) -> dict[str, Any]:
        """给界面看的（不含盐和摘要）"""
        return {
            "id": self.id,
            "name": self.name,
            "createdAt": self.created_at,
            "devices": self.devices,
            "deviceKeys": dict(self.device_keys),
            "controllers": list(self.controllers),
            # 设备名、系统：界面第一次渲染就能显示名字，不必等设备列表那次请求回来
            "deviceInfo": {c: dict(i) for c, i in self.device_info.items()},
            # 界面据此决定显示"扫码登录"还是"密码登录"；openid 本身不下发给客户端
            "wechat": bool(self.openid),
            "hasPassword": self.has_password,
            "nickname": self.nickname or None,
        }

    def device_entries(self) -> list[dict[str, str]]:
        """`/auth/devices` 的形状：每台带上它的控制台公钥（没有就是空串）。

        列表本身按登记顺序给（新的在最后），客户端只需要 control code 和公钥这两个字段。
        """
        now = int(time.time())
        return [
            {
                "code": code,
                "key": self.device_keys.get(code, ""),
                "name": self.device_info.get(code, {}).get("name", ""),
                "os": self.device_info.get(code, {}).get("os", ""),
                # 设备 WebSocket 连着就是在线（见 presence）；旧客户端只发 HTTP 心跳时按心跳算
                "online": now - self.device_seen.get(code, 0) < ONLINE_TTL,
            }
            for code in self.devices
        ]


@dataclass
class Token:
    token: str
    user_id: str
    created_at: int
    expires_at: int

    def to_json(self) -> dict[str, Any]:
        return {
            "token": self.token,
            "userId": self.user_id,
            "createdAt": self.created_at,
            "expiresAt": self.expires_at,
        }


class AccountStore:
    """一个 JSON 文件里的账号和登录凭证。线程安全（后台线程写文件时也用同一把锁）。"""

    def __init__(self, path: Path, *, rounds: int, token_ttl: int, max_users: int) -> None:
        self.path = path
        self.rounds = rounds
        self.token_ttl = token_ttl
        self.max_users = max_users
        self._lock = threading.RLock()
        self._users: list[User] = []
        self._tokens: list[Token] = []
        # 心跳这类高频改动先记账、晚点一起落盘（见 `mark_dirty` / `flush`）
        self._dirty = False
        self.load()

    # ── 读写文件 ──

    def load(self) -> None:
        with self._lock:
            if not self.path.exists():
                self._users, self._tokens = [], []
                return
            try:
                raw = json.loads(self.path.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                # 读坏了就当没有账号：不能因为一个坏文件让服务起不来
                self._users, self._tokens = [], []
                return
            self._users = [
                User(
                    id=u["id"],
                    name=u["name"],
                    salt=u["salt"],
                    hash=u["hash"],
                    rounds=int(u.get("rounds") or self.rounds),
                    created_at=int(u.get("createdAt") or 0),
                    devices=[str(d) for d in u.get("devices") or []],
                    device_keys={str(k): str(v) for k, v in (u.get("deviceKeys") or {}).items()},
                    controllers=[
                        str(k).lower()
                        for k in (u.get("controllers") or [])
                        if normalize_key(str(k))
                    ],
                    device_seen={str(k): int(v) for k, v in (u.get("deviceSeen") or {}).items()},
                    device_info={
                        str(k): {str(a): str(b) for a, b in (v or {}).items()}
                        for k, v in (u.get("deviceInfo") or {}).items()
                    },
                    openid=str(u.get("openid") or ""),
                    unionid=str(u.get("unionid") or ""),
                    nickname=str(u.get("nickname") or ""),
                )
                for u in raw.get("users") or []
            ]
            self._tokens = [
                Token(
                    token=t["token"],
                    user_id=t["userId"],
                    created_at=int(t.get("createdAt") or 0),
                    expires_at=int(t.get("expiresAt") or 0),
                )
                for t in raw.get("tokens") or []
            ]

    def _write(self) -> None:
        """原子写：临时文件 + `os.replace`"""
        data = {
            "version": VERSION,
            "users": [u.to_json() for u in self._users],
            "tokens": [t.to_json() for t in self._tokens],
        }
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".json.tmp")
        with tmp.open("w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=2)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, self.path)
        self._dirty = False
        try:  # 文件里有盐和摘要，别人别读
            self.path.chmod(0o600)
        except OSError:
            pass

    def mark_dirty(self) -> None:
        """标记"有改动还没落盘"。

        心跳每 30 秒每台设备一次，之前每次都把整个 `accounts.json`（含所有账号的密码摘要）
        重写一遍并 fsync，还握着这把全局锁——设备一多，所有 HTTP 请求都在排队等落盘。
        现在心跳只记账，由后台每几秒合并写一次（见 `app.main` 的 flush 任务）；
        注册、登录、改密码、设备增删这些低频又重要的改动仍然立刻写。
        """
        with self._lock:
            self._dirty = True

    def flush(self) -> bool:
        """把记账的改动写下去（没有就什么都不做）。返回这次有没有写"""
        with self._lock:
            if not self._dirty:
                return False
            self._write()
            return True

    # ── 查询 ──

    def _find(self, name: str) -> User | None:
        key = name.strip().lower()
        return next((u for u in self._users if u.name.lower() == key), None)

    def _find_openid(self, openid: str) -> User | None:
        """openid 是微信账号的唯一标识；密码账号的 openid 为空，不会被这里匹配到"""
        if not openid:
            return None
        return next((u for u in self._users if u.openid and u.openid == openid), None)

    def user_by_id(self, user_id: str) -> User | None:
        """按 id 找账号（没有就是 `None`）：WebSocket 推"列表变了"时要重新算一遍列表"""
        with self._lock:
            return next((u for u in self._users if u.id == user_id), None)

    def _find_token(self, token: str) -> Token | None:
        now = int(time.time())
        # 顺手清掉过期的
        self._tokens = [t for t in self._tokens if t.expires_at > now]
        return next((t for t in self._tokens if t.token == token), None)

    @property
    def user_count(self) -> int:
        with self._lock:
            return len(self._users)

    # ── 注册 / 登录 / 退出 ──

    def register(self, name: str, password: str) -> tuple[User, Token]:
        name = check_name(name)
        check_password(password)
        with self._lock:
            if self._find(name) is not None:
                raise StoreError("name_taken", "that account name is already taken")
            if len(self._users) >= self.max_users:
                raise StoreError("too_many_users", f"this server allows at most {self.max_users} accounts")
            salt = security.new_salt()
            user = User(
                id=security.new_id(),
                name=name,
                salt=salt,
                hash=security.hash_password(password, salt, self.rounds),
                rounds=self.rounds,
                created_at=int(time.time()),
            )
            self._users.append(user)
            token = self._issue(user)
            self._write()
            return user, token

    def login(self, name: str, password: str) -> tuple[User, Token]:
        with self._lock:
            user = self._find(name)
            if user is None:
                raise StoreError("no_such_user", "no such account on this server")
            if not user.has_password:
                raise StoreError(
                    "no_password",
                    "this account signs in with WeChat; scan the QR code on the sign-in screen",
                )
            ok, _ = security.verify_password(password, user.salt, user.hash, user.rounds)
            if not ok:
                raise StoreError("wrong_password", "wrong password")
            # 迭代次数调大过：登录成功顺手升级这个账号的摘要
            if user.rounds != self.rounds:
                user.hash = security.hash_password(password, user.salt, self.rounds)
                user.rounds = self.rounds
            token = self._issue(user)
            self._write()
            return user, token

    def logout(self, token: str) -> bool:
        with self._lock:
            before = len(self._tokens)
            self._tokens = [t for t in self._tokens if t.token != token]
            removed = len(self._tokens) != before
            if removed:
                self._write()
            return removed

    # ── 微信登录（扫码 / 小程序直接登录）──

    def _fresh_name(self) -> str:
        """给微信账号自动起一个内部名字（唯一、符合 check_name）；昵称只用于显示"""
        for _ in range(16):
            name = "wx_" + security.new_token()[:8].lower().replace("-", "0").replace("_", "1")
            if self._find(name) is None:
                return name
        # 极小概率连续撞名：带时间戳兜底
        return "wx_" + str(int(time.time()))

    def login_wechat(
        self,
        openid: str,
        unionid: str = "",
        nickname: str = "",
    ) -> tuple[User, Token]:
        """扫码确认后登录：找这个 openid 的账号，没有就建一个，然后发凭证。

        设备绑定自动成立：设备 WebSocket 报到时 `claim_device` 把控制码记到当前账号上，
        而当前账号就是由 openid 决定的——同一个微信用户换设备扫码，看到的还是同一份设备列表。
        """
        openid = (openid or "").strip()
        if not openid:
            raise StoreError("bad_openid", "WeChat returned an empty openid")
        nickname = (nickname or "").strip()[:32]
        with self._lock:
            user = self._find_openid(openid)
            if user is None:
                if len(self._users) >= self.max_users:
                    raise StoreError(
                        "too_many_users", f"this server allows at most {self.max_users} accounts"
                    )
                user = User(
                    id=security.new_id(),
                    name=self._fresh_name(),
                    salt="",
                    hash="",
                    rounds=0,
                    created_at=int(time.time()),
                    openid=openid,
                    unionid=(unionid or "").strip()[:64],
                    nickname=nickname,
                )
                self._users.append(user)
            else:
                if unionid and not user.unionid:
                    user.unionid = unionid.strip()[:64]
                if nickname:
                    user.nickname = nickname
            token = self._issue(user)
            self._write()
            return user, token

    def _issue(self, user: User) -> Token:
        now = int(time.time())
        token = Token(
            token=security.new_token(),
            user_id=user.id,
            created_at=now,
            expires_at=now + self.token_ttl,
        )
        self._tokens = [t for t in self._tokens if t.user_id != user.id or t.expires_at > now]
        self._tokens.append(token)
        return token

    def change_password(self, user: User, old_password: str, new_password: str) -> None:
        """改密码：密码账号要验旧的；微信账号还没有密码，直接设第一个。

        改完这个账号之前发出的凭证全部作废（别的设备要重新登录）。
        """
        check_password(new_password)
        with self._lock:
            target = next((u for u in self._users if u.id == user.id), None)
            if target is None:
                raise StoreError("bad_token", "this login is no longer valid, sign in again")
            if target.has_password:
                ok, _ = security.verify_password(old_password, target.salt, target.hash, target.rounds)
                if not ok:
                    raise StoreError("wrong_password", "the current password is wrong")
            # 换盐重算（同一个密码也不会得到同样的摘要）
            target.salt = security.new_salt()
            target.rounds = self.rounds
            target.hash = security.hash_password(new_password, target.salt, self.rounds)
            self._tokens = [t for t in self._tokens if t.user_id != user.id]
            self._write()

    # ── 凭证 ──

    def user_for_token(self, token: str) -> User:
        with self._lock:
            found = self._find_token(token)
            if found is None:
                raise StoreError("bad_token", "this login is no longer valid, sign in again")
            user = next((u for u in self._users if u.id == found.user_id), None)
            if user is None:
                raise StoreError("bad_token", "this login is no longer valid, sign in again")
            return user

    # ── 账号下的设备（"本账号设备"）──

    def _target(self, user: User) -> User:
        """按 id 取当前那份账号数据（调用方手里的 `user` 可能是几步之前的引用）"""
        target = next((u for u in self._users if u.id == user.id), None)
        if target is None:
            raise StoreError("bad_token", "this login is no longer valid, sign in again")
        return target

    def device_owner(self, code: str) -> User | None:
        """这个控制码属于哪个账号（没有就是 `None`）"""
        with self._lock:
            return next((u for u in self._users if code in u.devices), None)

    def claim_device(self, user: User, code: str, name: str, os_name: str) -> User:
        """设备通过 WebSocket 报到：把控制码绑到这个账号上，记下名字和系统。

        一个控制码只属于一个账号（控制码由中转服务器全局分配，不会重复）：先报到的那个账号拥有它，
        别的账号想用同一个码会被拒绝——接管只能由原账号先删掉那台设备。
        """
        codes = normalize_codes([code])
        if not codes:
            raise StoreError("bad_device", "device code must be 6 digits")
        code = codes[0]
        with self._lock:
            target = self._target(user)
            owner = self.device_owner(code)
            if owner is not None and owner.id != target.id:
                raise StoreError("device_taken", "this device code belongs to another account")
            if code not in target.devices:
                target.devices.append(code)
            target.device_seen[code] = int(time.time())
            target.device_info[code] = {"name": name.strip()[:64], "os": os_name.strip()[:64]}
            self._write()
            return target

    def add_device(self, user: User, code: str, key: str = "") -> User:
        """把一台设备登记到账号里（HTTP `POST /auth/devices`）。

        和"整表替换"不一样：只动这一台，不会把账号里其它设备冲掉。
        控制码已经属于别的账号时报 `device_taken`（得先由那个账号删掉）。
        """
        code = require_code(code)
        key = normalize_key(key)
        with self._lock:
            target = self._target(user)
            owner = self.device_owner(code)
            if owner is not None and owner.id != target.id:
                raise StoreError("device_taken", "this device code belongs to another account")
            changed = False
            if code not in target.devices:
                target.devices.append(code)
                changed = True
            if key and target.device_keys.get(code) != key:
                target.device_keys[code] = key
                changed = True
            if changed:
                self._write()
            return target

    def update_device(
        self, user: User, code: str, *, key: str | None = None, name: str | None = None, os_name: str | None = None
    ) -> User:
        """改一台设备的公钥 / 名字 / 系统（HTTP `PATCH /auth/devices/<code>`）。

        设备不在这个账号里就报错（`device_not_in_account`），不会顺手把它加进去。
        """
        code = require_code(code)
        with self._lock:
            target = self._target(user)
            if code not in target.devices:
                raise StoreError("device_not_in_account", "that device isn't in this account")
            changed = False
            if key is not None:
                key = normalize_key(key)
                if key and target.device_keys.get(code) != key:
                    target.device_keys[code] = key
                    changed = True
            info = dict(target.device_info.get(code) or {})
            if name is not None and name.strip():
                info["name"] = name.strip()[:64]
                changed = True
            if os_name is not None and os_name.strip():
                info["os"] = os_name.strip()[:64]
                changed = True
            if changed:
                target.device_info[code] = info
                self._write()
            return target

    def remove_device(self, user: User, code: str) -> User:
        """把一台设备从账号里移除（HTTP `DELETE /auth/devices/<code>`）。

        只动这一台：它的公钥、心跳、名字一起清掉。它下次登录还会自己登记回来。
        """
        code = require_code(code)
        with self._lock:
            target = self._target(user)
            if code not in target.devices:
                raise StoreError("device_not_in_account", "that device isn't in this account")
            target.devices.remove(code)
            target.device_keys.pop(code, None)
            target.device_seen.pop(code, None)
            target.device_info.pop(code, None)
            self._write()
            return target

    def heartbeat(
        self, user: User, code: str, *, name: str | None = None, os_name: str | None = None
    ) -> list[dict[str, str]]:
        """一台设备报到（HTTP，每 30 秒一次）：记下它现在在线；带上名字 / 系统就顺便更新。

        名字以前只有设备的 WebSocket 报到（`claim_device`）时才写，于是：改了计算机名不重启
        就永远不更新、WebSocket 没连上时名字一直是旧的。现在 HTTP 这条路也能把名字带上来。

        在线状态只记账、不立即落盘（见 `mark_dirty`）；只有"这台设备第一次出现"这种结构变化才马上写。
        """
        code = require_code(code)
        with self._lock:
            target = self._target(user)
            if code not in target.devices:
                target.devices.append(code)
                self._write()
            target.device_seen[code] = int(time.time())
            if (name is not None and name.strip()) or (os_name is not None and os_name.strip()):
                info = dict(target.device_info.get(code) or {})
                if name is not None and name.strip():
                    info["name"] = name.strip()[:64]
                if os_name is not None and os_name.strip():
                    info["os"] = os_name.strip()[:64]
                if info != (target.device_info.get(code) or {}):
                    target.device_info[code] = info
            self.mark_dirty()
            return target.device_entries()

    # ── 管理后台（/admin）：跨账号看设备、手动改绑 / 解绑 ──

    def list_users(self) -> list[User]:
        """所有账号（管理后台的账户列表用；给界面看的字段由调用方自己挑，盐 never 出去）"""
        with self._lock:
            return list(self._users)

    def list_devices(self) -> list[dict[str, Any]]:
        """所有账号下的所有设备：控制码、归属账号、名字 / 系统、在线状态。

        在线的算法和 `device_entries` 一致（心跳 / WebSocket 报到算，超过 `ONLINE_TTL` 算离线）。
        """
        now = int(time.time())
        with self._lock:
            out: list[dict[str, Any]] = []
            for u in self._users:
                for code in u.devices:
                    info = u.device_info.get(code) or {}
                    out.append(
                        {
                            "code": code,
                            "ownerId": u.id,
                            "ownerName": u.name,
                            "name": info.get("name", ""),
                            "os": info.get("os", ""),
                            "online": now - u.device_seen.get(code, 0) < ONLINE_TTL,
                            "hasKey": bool(u.device_keys.get(code)),
                        }
                    )
            return out

    def admin_bind(self, user_id: str, code: str) -> tuple[User, str | None]:
        """管理后台改绑：把控制码绑到指定账号。

        * 码已经属于别的账号：从那边摘下来（公钥、心跳、名字跟着设备走——同一台机器），挂到新账号；
        * 码还没有任何账号认领：当作新登记一台（名字和系统等设备下次报到时补上）；
        * 码已经在这个账号里：什么都不动。

        返回 `(新账号, 原账号 id)`；原账号不存在或码非法报 `StoreError`。
        """
        code = require_code(code)
        with self._lock:
            target = next((u for u in self._users if u.id == user_id), None)
            if target is None:
                raise StoreError("no_such_user", "no such account on this server")
            owner = next((u for u in self._users if code in u.devices), None)
            old_id = owner.id if owner is not None else None
            keys = seen = info = None
            if owner is not None:
                owner.devices.remove(code)
                keys = owner.device_keys.pop(code, None)
                seen = owner.device_seen.pop(code, None)
                info = owner.device_info.pop(code, None)
            if code not in target.devices:
                target.devices.append(code)
            if keys is not None:
                target.device_keys[code] = keys
            if seen is not None:
                target.device_seen[code] = seen
            if info is not None:
                target.device_info[code] = info
            self._write()
            return target, old_id

    def admin_unbind(self, code: str) -> User | None:
        """管理后台解绑：把控制码从它现在的账号里摘掉（没有账号认领就报错）。

        公钥、心跳、名字一起清掉——和账号自己 `DELETE /auth/devices/<code>` 的效果一样，
        只是不需要那个账号的登录凭证。设备下次登录会自己登记回来。
        """
        code = require_code(code)
        with self._lock:
            owner = next((u for u in self._users if code in u.devices), None)
            if owner is None:
                raise StoreError("device_not_found", "no account has this device code")
            owner.devices.remove(code)
            owner.device_keys.pop(code, None)
            owner.device_seen.pop(code, None)
            owner.device_info.pop(code, None)
            self._write()
            return owner

    def trust_controller(self, user: User, key: str) -> User:
        """把一个控制端公钥登记到这个账号（网页控制台 / 手机页），同账号被控端会信任它。

        最多保留 16 个，新的在前；网页控制台的身份是容器级的，换容器 / 删 data 后会有新公钥。
        """
        key = normalize_key(key)
        if not key:
            raise StoreError("bad_controller", "controller key must be 64 hex characters")
        with self._lock:
            target = next((u for u in self._users if u.id == user.id), None)
            if target is None:
                raise StoreError("bad_token", "this login is no longer valid, sign in again")
            if key not in target.controllers:
                target.controllers.insert(0, key)
                del target.controllers[16:]
                self._write()
            return target

# ── 校验 ──

NAME_MIN, NAME_MAX = 2, 20
PASSWORD_MIN, PASSWORD_MAX = 6, 128


def check_name(name: str) -> str:
    name = (name or "").strip()
    if not (NAME_MIN <= len(name) <= NAME_MAX):
        raise StoreError("bad_name", f"account name must be {NAME_MIN} to {NAME_MAX} characters")
    if not all(c.isalnum() or c in "_-." for c in name):
        raise StoreError("bad_name", "account name can only contain letters, digits, _ - .")
    return name


def check_password(password: str) -> None:
    length = len(password or "")
    if not (PASSWORD_MIN <= length <= PASSWORD_MAX):
        raise StoreError("bad_password", f"password must be {PASSWORD_MIN} to {PASSWORD_MAX} characters")


def require_code(code: object) -> str:
    """写接口的入口校验：必须是 6 位数字且不以 0 开头，否则报错。

    `normalize_codes` 是"能救就救"（批量清洗、兼容旧数据时用）；
    写接口不能静默吐掉一个码——那等于把设备从账号里删了，而且界面上看不出来。
    """
    text = str(code or "").strip()
    if not (len(text) == 6 and text.isdigit() and text[0] != "0"):
        raise StoreError("bad_device", "device code must be 6 digits")
    return text


def normalize_key(key: str) -> str:
    """只留 64 位十六进制的控制台公钥，别的当作没有"""
    text = "".join(c for c in str(key).lower() if c in "0123456789abcdef")
    return text if len(text) == 64 else ""


def normalize_codes(codes: list[str]) -> list[str]:
    """只留 6 位数字且不以 0 开头的设备ID，去重保序"""
    out: list[str] = []
    for code in codes:
        digits = "".join(c for c in str(code) if c.isdigit())
        if len(digits) == 6 and digits[0] != "0" and digits not in out:
            out.append(digits)
    return out
