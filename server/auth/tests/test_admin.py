"""管理后台（/admin）的接口测试。

覆盖的是这几件事：

* 没配密码（`NIFE_REMOTE_AUTH_ADMIN_PASSWORD` 空）时后台所有路由都是 403（功能关闭）；
* 密码不对是 401；配了密码之后，后台数据路由都要 `X-Admin-Token`，退出登录之后作废；
* 改绑：控制码从原账号移到指定账号（公钥、名字跟着设备走），新旧账号各自的设备列表都对；
* 新绑：还没被任何账号认领的控制码可以直接绑到某个账号；
* 解绑：设备从账号里摘掉；解绑一个没人认领的码是 404；
* 后台接口 never 泄露密码摘要（账户列表里只有 id / 名字 / 设备数这些）。

环境变量在 `conftest.py` 里设好（`NIFE_REMOTE_AUTH_ADMIN_PASSWORD=test-admin-password`）。
所有用例共用同一个账号文件，控制码一律现取（`new_code()`），不写死。
"""

from __future__ import annotations

import dataclasses
import secrets

import pytest
from fastapi.testclient import TestClient

from app import main as main_mod
from app.main import app, store

ADMIN_PASSWORD = main_mod.settings.admin_password


@pytest.fixture()
def client():
    with TestClient(app) as c:
        yield c


def new_code() -> str:
    """一个还没被任何账号占用的控制码"""
    while True:
        code = str(secrets.randbelow(900000) + 100000)
        if store.device_owner(code) is None:
            return code


def register(client: TestClient, name: str) -> dict:
    r = client.post("/auth/register", json={"name": name, "password": "secret123"})
    assert r.status_code == 200, r.text
    return r.json()


def admin_headers(client: TestClient, password: str = ADMIN_PASSWORD) -> dict[str, str]:
    r = client.post("/admin/login", json={"password": password})
    assert r.status_code == 200, r.text
    return {"X-Admin-Token": r.json()["token"]}


def test_disabled_when_password_not_set(client: TestClient, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(
        main_mod, "settings", dataclasses.replace(main_mod.settings, admin_password="")
    )
    assert client.get("/admin").status_code == 403
    assert client.post("/admin/login", json={"password": "x"}).status_code == 403
    assert client.get("/admin/api/devices").status_code == 403


def test_login_guards_and_logout(client: TestClient) -> None:
    assert client.post("/admin/login", json={"password": "wrong"}).status_code == 401
    # 没带登录态：401
    assert client.get("/admin/api/devices").status_code == 401
    assert client.get("/admin/api/devices", headers={"X-Admin-Token": "nope"}).status_code == 401
    hdr = admin_headers(client)
    assert client.get("/admin/api/devices", headers=hdr).status_code == 200
    assert client.get("/admin", headers=hdr).status_code == 200
    # 退出之后登录态作废
    client.post("/admin/logout", headers=hdr)
    assert client.get("/admin/api/devices", headers=hdr).status_code == 401


def test_bind_moves_device_between_accounts(client: TestClient) -> None:
    hdr = admin_headers(client)
    a = register(client, "admin_a")
    b = register(client, "admin_b")
    code = new_code()
    ha = {"Authorization": f"Bearer {a['token']}"}
    hb = {"Authorization": f"Bearer {b['token']}"}
    assert client.post("/auth/devices", json={"code": code, "key": "a" * 64}, headers=ha).status_code == 200
    # 改绑到 B：从 A 摘掉，公钥跟着设备走
    r = client.post("/admin/api/bind", json={"code": code, "accountId": b["user"]["id"]}, headers=hdr)
    assert r.status_code == 200, r.text
    assert store.device_owner(code).id == b["user"]["id"]
    dev = next(d for d in client.get("/admin/api/devices", headers=hdr).json()["devices"] if d["code"] == code)
    assert dev["ownerId"] == b["user"]["id"] and dev["hasKey"]
    b_devs = client.get("/auth/devices", headers=hb).json()["devices"]
    a_devs = client.get("/auth/devices", headers=ha).json()["devices"]
    assert any(d["code"] == code for d in b_devs)
    assert all(d["code"] != code for d in a_devs)
    # 解绑：B 不再有它；没人认领的码是 404
    assert client.post("/admin/api/unbind", json={"code": code}, headers=hdr).status_code == 200
    assert store.device_owner(code) is None
    assert client.post("/admin/api/unbind", json={"code": new_code()}, headers=hdr).status_code == 404


def test_bind_unknown_code_registers_it(client: TestClient) -> None:
    hdr = admin_headers(client)
    a = register(client, "admin_d")["user"]
    code = new_code()
    r = client.post("/admin/api/bind", json={"code": code, "accountId": a["id"]}, headers=hdr)
    assert r.status_code == 200, r.text
    assert store.device_owner(code).id == a["id"]
    # 非法控制码：400
    assert client.post(
        "/admin/api/bind", json={"code": "12345", "accountId": a["id"]}, headers=hdr
    ).status_code == 400
    # 不存在的账号：404
    assert client.post(
        "/admin/api/bind", json={"code": code, "accountId": "u_nope"}, headers=hdr
    ).status_code == 404


def test_accounts_payload_has_no_secrets(client: TestClient) -> None:
    hdr = admin_headers(client)
    register(client, "admin_e")
    body = client.get("/admin/api/accounts", headers=hdr)
    assert body.status_code == 200
    acc = next(a for a in body.json()["accounts"] if a["name"] == "admin_e")
    assert acc["hasPassword"] is True and acc["deviceCount"] == 0
    text = body.text
    assert "salt" not in text and "hash" not in text