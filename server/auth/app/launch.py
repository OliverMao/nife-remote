"""手机控制的启动令牌（账号服务签，网页控制台验）。

小程序不能用 QUIC，也不方便在 WebView 之外重新实现一遍画面解码。所以手机控制复用现有的
网页控制台（`client/web`）：小程序拿到一个**短期、一次性**的启动链接，在 `web-view` 里打开；
网页控制台验证链接后，自动连到指定的设备。

令牌格式（两个服务必须一致）：

```text
base64url(JSON 负载) "." base64url(HMAC-SHA256(secret, base64url(JSON 负载)))
负载：{"sub": "用户 id", "code": "6 位设备ID", "exp": Unix 秒, "jti": "随机串", "settings": 画质}
```

* `base64url` 不带 `=` 填充（和 `security.new_token` 一样）；
* `jti` 由网页控制台记下、用过一次就不能再用；
* `settings` 是手机端的画质预设（网页控制台原样交给会话）。
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import secrets
import time
from typing import Any

# 手机端的画质：屏幕小、网络可能是 4G/5G，先给一个清楚的 900p、20 fps
MOBILE_SETTINGS: dict[str, Any] = {
    "fps": 20,
    "bitrateKbps": 2500,
    "maxShort": 900,
    "adaptive": True,
    "codec": "h264",
}


def _b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode().rstrip("=")


def issue(secret: str, user_id: str, code: str, ttl: int) -> tuple[str, int]:
    """签一个启动令牌，返回 `(token, expiresAt)`。"""
    now = int(time.time())
    expires_at = now + ttl
    payload = {
        "sub": user_id,
        "code": code,
        "exp": expires_at,
        "jti": secrets.token_urlsafe(12),
        "settings": MOBILE_SETTINGS,
    }
    body = _b64(json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode())
    signature = hmac.new(secret.encode(), body.encode("ascii"), hashlib.sha256).digest()
    return f"{body}.{_b64(signature)}", expires_at
