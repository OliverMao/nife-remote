"""扫码登录的端到端测试：微信走 mock，不访问外网，也不碰默认的 /data。

环境变量在 `conftest.py` 里设好（所有测试共用一份，免得各个文件互相踩）。
"""

from __future__ import annotations

import pytest
from fastapi.testclient import TestClient

from app.main import app
from app.qrlogin import QrError, QrStore

client = TestClient(app)


def _new_ticket() -> str:
    r = client.post("/auth/qr")
    assert r.status_code == 200, r.text
    return r.json()["ticket"]


def test_health_reports_wechat_mock() -> None:
    body = client.get("/health").json()
    assert "qrLogin" in body["features"]
    assert body["wechat"]["mock"] is True
    # secret 永远不下发
    assert "secret" not in str(body).lower()


def test_qr_login_flow_and_openid_binding() -> None:
    r = client.post("/auth/qr", json={"name": "MAO7"})
    assert r.status_code == 200, r.text
    created = r.json()
    ticket = created["ticket"]
    assert len(ticket) == 32  # 微信小程序码 scene 的上限
    assert ticket in created["content"]
    assert created["ttl"] > 0
    # 测试环境是 mock：不生成真实小程序码，但保留 content 给旧二维码流程
    assert created["image"] == ""
    assert created["imageError"] == "wx_mock"

    assert client.get(f"/auth/qr/{ticket}").json()["state"] == "pending"
    scanned = client.post(f"/auth/qr/{ticket}/scan", json={}).json()
    assert scanned["state"] == "scanned"
    # 小程序确认框里显示申请二维码的这台电脑
    assert scanned["client"] == "MAO7"

    r = client.post(
        f"/auth/qr/{ticket}/confirm",
        json={"code": "mock-openid:openid-alice", "nickname": "小明"},
    )
    assert r.status_code == 200, r.text
    confirmed = r.json()
    assert confirmed["state"] == "confirmed"
    assert confirmed["user"]["wechat"] is True
    assert confirmed["user"]["hasPassword"] is False
    assert confirmed["user"]["nickname"] == "小明"
    token = confirmed["token"]

    # 桌面端轮询取到同一张票据的凭证
    polled = client.get(f"/auth/qr/{ticket}").json()
    assert polled["state"] == "confirmed"
    assert polled["token"] == token
    assert polled["user"]["id"] == confirmed["user"]["id"]

    # 已经用过的票据不能再确认
    again = client.post(f"/auth/qr/{ticket}/confirm", json={"code": "mock-openid:openid-bob"})
    assert again.status_code == 409
    assert again.json()["error"]["code"] == "qr_used"

    # 同一个 openid 再登录：还是同一个账号（设备列表也还是那一份）
    relogin = client.post("/auth/wx/login", json={"code": "mock-openid:openid-alice"})
    assert relogin.status_code == 200, relogin.text
    assert relogin.json()["user"]["id"] == confirmed["user"]["id"]

    other = client.post("/auth/wx/login", json={"code": "mock-openid:openid-bob"})
    assert other.status_code == 200
    assert other.json()["user"]["id"] != confirmed["user"]["id"]

    # 微信账号没有密码，不能用账号密码登录
    r = client.post(
        "/auth/login",
        json={"name": confirmed["user"]["name"], "password": "whatever"},
    )
    assert r.status_code == 400
    assert r.json()["error"]["code"] == "no_password"


def test_qr_create_returns_a_real_mini_program_code(monkeypatch) -> None:
    from dataclasses import replace

    import app.main as main_mod
    from app.wechat import MiniCode

    seen: list[str] = []

    async def fake(scene: str, **kwargs):
        seen.append(scene)
        assert len(scene) == 32
        assert kwargs["page"] == "pages/scan/scan"
        assert kwargs["appid"] == "wx_test_code"
        return MiniCode(image=b"mini", content_type="image/png")

    monkeypatch.setattr(
        main_mod,
        "settings",
        replace(main_mod.settings, wechat_mock=False, wechat_appid="wx_test_code", wechat_secret="s"),
    )
    monkeypatch.setattr(main_mod, "mini_program_code", fake)

    r = client.post("/auth/qr", json={"name": "PC"})
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["ticket"] == seen[0]
    assert body["image"].startswith("data:image/png;base64,")
    assert body["mock"] is False
    assert "imageError" not in body
    assert client.get(f"/auth/qr/{body['ticket']}").json()["state"] == "pending"
    client.post(f"/auth/qr/{body['ticket']}/cancel")


def test_qr_create_keeps_legacy_content_when_mini_code_fails(monkeypatch) -> None:
    from dataclasses import replace

    import app.main as main_mod
    from app.wechat import WeChatError

    async def fail(*args, **kwargs):
        raise WeChatError("wx_code_page_invalid", "not published", 502)

    monkeypatch.setattr(
        main_mod,
        "settings",
        replace(main_mod.settings, wechat_mock=False, wechat_appid="wx_test_code", wechat_secret="s"),
    )
    monkeypatch.setattr(main_mod, "mini_program_code", fail)

    r = client.post("/auth/qr", json={"name": "PC"})
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["image"] == ""
    assert body["imageError"] == "wx_code_page_invalid"
    # 旧客户端仍然可以把这个 content 画成二维码
    assert body["ticket"] in body["content"]
    assert client.get(f"/auth/qr/{body['ticket']}").json()["state"] == "pending"
    client.post(f"/auth/qr/{body['ticket']}/cancel")


def test_wx_account_can_set_a_password_later() -> None:
    login = client.post("/auth/wx/login", json={"code": "mock-openid:openid-frank"})
    assert login.status_code == 200, login.text
    token = login.json()["token"]
    name = login.json()["user"]["name"]

    r = client.post(
        "/auth/password",
        headers={"Authorization": f"Bearer {token}"},
        json={"old_password": "", "new_password": "secret123"},
    )
    assert r.status_code == 200, r.text
    # 新版本把更新后的账号一起返回，客户端不用再请求一次就知道“已经有密码了”
    assert r.json()["user"]["hasPassword"] is True

    # 改密码会作废旧凭证；之后密码登录也能回到同一个账号
    assert client.get(
        "/auth/me", headers={"Authorization": f"Bearer {token}"}
    ).status_code == 401
    again = client.post("/auth/login", json={"name": name, "password": "secret123"})
    assert again.status_code == 200, again.text
    assert again.json()["user"]["id"] == login.json()["user"]["id"]
    assert again.json()["user"]["hasPassword"] is True


def test_device_claim_binds_control_code_to_openid_account() -> None:
    login = client.post("/auth/wx/login", json={"code": "mock-openid:openid-carol"})
    assert login.status_code == 200, login.text
    token = login.json()["token"]
    user_id = login.json()["user"]["id"]

    with client.websocket_connect(f"/auth/ws?token={token}") as ws:
        assert ws.receive_json()["type"] == "devices"
        ws.send_json({"type": "hello", "code": "654321", "name": "PC", "os": "TestOS"})
        pushed = ws.receive_json()
        assert any(d["code"] == "654321" for d in pushed["devices"])

    devices = client.get(
        "/auth/devices", headers={"Authorization": f"Bearer {token}"}
    ).json()["devices"]
    assert any(d["code"] == "654321" for d in devices)

    # 同一设备换一个 openid 来报到：控制码已经属于 carol 的账号，必须被拒绝
    other = client.post("/auth/wx/login", json={"code": "mock-openid:openid-dave"}).json()
    assert other["user"]["id"] != user_id
    with client.websocket_connect(f"/auth/ws?token={other['token']}") as ws:
        ws.receive_json()
        ws.send_json({"type": "hello", "code": "654321", "name": "PC", "os": "TestOS"})
        rejected = ws.receive_json()
        assert rejected["type"] == "error"
        assert rejected["code"] == "device_taken"


def test_web_launch_link_is_signed_and_account_scoped(monkeypatch) -> None:
    import base64
    import hashlib
    import hmac
    import json
    from urllib.parse import parse_qs, urlparse

    import app.main as main_mod

    async def no_key() -> str:
        return ""

    monkeypatch.setattr(main_mod, "_web_controller_key", no_key)

    login = client.post("/auth/wx/login", json={"code": "mock-openid:openid-grace"}).json()
    headers = {"Authorization": f"Bearer {login['token']}"}
    saved = client.post(
        "/auth/devices",
        headers=headers,
        json={"code": "123456", "key": ""},
    )
    assert saved.status_code == 200, saved.text

    r = client.post("/auth/web/launch", headers=headers, json={"code": "123456"})
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["signed"] is True
    assert body["url"].startswith("https://console.test/launch?token=")
    assert "code=123456" in body["url"]

    token = parse_qs(urlparse(body["url"]).query)["token"][0]
    payload_b64, signature = token.split(".")
    expected = base64.urlsafe_b64encode(
        hmac.new(b"test-launch-secret", payload_b64.encode(), hashlib.sha256).digest()
    ).decode().rstrip("=")
    assert hmac.compare_digest(signature, expected)
    claims = json.loads(base64.urlsafe_b64decode(payload_b64 + "=" * (-len(payload_b64) % 4)))
    assert claims["sub"] == login["user"]["id"]
    assert claims["code"] == "123456"
    assert claims["settings"]["codec"] == "h264"
    assert claims["exp"] == body["expiresAt"]

    # 不是自己账号里的设备：不能拿它做手机控制的启动链接
    other = client.post("/auth/wx/login", json={"code": "mock-openid:openid-heidi"}).json()
    denied = client.post(
        "/auth/web/launch",
        headers={"Authorization": f"Bearer {other['token']}"},
        json={"code": "123456"},
    )
    assert denied.status_code == 403
    assert denied.json()["error"]["code"] == "device_not_in_account"


def test_web_launch_registers_the_web_controller_key(monkeypatch) -> None:
    import app.main as main_mod

    key = "ab" * 32

    async def web_key() -> str:
        return key

    monkeypatch.setattr(main_mod, "_web_controller_key", web_key)
    login = client.post("/auth/wx/login", json={"code": "mock-openid:openid-webkey"}).json()
    headers = {"Authorization": f"Bearer {login['token']}"}
    saved = client.post(
        "/auth/devices",
        headers=headers,
        json={"code": "222222", "key": ""},
    )
    assert saved.status_code == 200, saved.text

    r = client.post("/auth/web/launch", headers=headers, json={"code": "222222"})
    assert r.status_code == 200, r.text
    me = client.get("/auth/me", headers=headers).json()["user"]
    assert key in me["controllers"]


def test_cancel_and_expiry() -> None:
    ticket = _new_ticket()
    assert client.post(f"/auth/qr/{ticket}/cancel").json()["state"] == "canceled"
    r = client.post(f"/auth/qr/{ticket}/confirm", json={"code": "mock-openid:openid-eve"})
    assert r.status_code == 409
    assert r.json()["error"]["code"] == "qr_canceled"

    expired = QrStore(ttl=0, per_minute=10)
    t = expired.create("test")
    assert expired.snapshot(t.ticket)["state"] == "expired"
    with pytest.raises(QrError) as info:
        expired.scan(t.ticket)
    assert info.value.code == "qr_expired"


def test_unknown_ticket_is_404() -> None:
    assert client.get("/auth/qr/not-a-ticket").status_code == 404
