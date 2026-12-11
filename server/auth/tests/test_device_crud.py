"""设备列表（"我的设备"）的接口测试。

覆盖的是这次重构的几件事：

* 单设备的 `POST` / `PATCH` / `DELETE`，不会像整表替换那样把别的设备冲掉；
* 整表替换的 `PUT /auth/devices` 已经删了（它就是丢设备的根源），请求它会拿到 405；
* 非法控制码要**报错**，不能静默丢掉（以前丢一台设备，界面上根本看不出来）；
* HTTP 心跳带 `name` / `os`，WebSocket 没连上时设备名也能保持新鲜；
* 心跳只记账、合并落盘（不再每台设备每 30 秒重写一次整个账号文件）；
* WebSocket 的凭证走 `Authorization` 请求头；新客户端只收 `changed`，老客户端仍然收全量。

环境变量在 `conftest.py` 里设好。所有用例共用同一个账号文件，所以控制码一律现取
（`new_code()`），不写死——写死的码会被上一个用例的账号占用，然后这个用例莫名 409。
"""

from __future__ import annotations

import secrets

import pytest
from fastapi.testclient import TestClient
from starlette.websockets import WebSocketDisconnect

from app.main import app, store

KEY_A = "a" * 64
KEY_B = "b" * 64


@pytest.fixture()
def client():
    """带 lifespan 的客户端（合并落盘那个后台任务要靠它起来）"""
    with TestClient(app) as c:
        yield c


def new_code() -> str:
    """一个还没被任何账号占用的控制码"""
    while True:
        code = str(secrets.randbelow(900000) + 100000)
        if store.device_owner(code) is None:
            return code


def _register(client: TestClient) -> dict:
    name = "dev_" + secrets.token_hex(4)
    r = client.post("/auth/register", json={"name": name, "password": "secret123"})
    assert r.status_code == 200, r.text
    token = r.json()["token"]
    return {"name": name, "token": token, "auth": {"Authorization": f"Bearer {token}"}}


@pytest.fixture()
def account(client):
    return _register(client)


def get_devices(client, account) -> dict:
    r = client.get("/auth/devices", headers=account["auth"])
    assert r.status_code == 200, r.text
    return r.json()


# ── 单设备增删改 ──


def test_add_patch_delete_only_touch_that_one_device(client, account):
    first, second = new_code(), new_code()

    r = client.post(
        "/auth/devices", json={"code": first, "key": KEY_A}, headers=account["auth"]
    )
    assert r.status_code == 200, r.text
    assert [d["code"] for d in r.json()["devices"]] == [first]

    # 再登记一台，前一台不能被动到
    client.post(
        "/auth/devices", json={"code": second, "key": KEY_B}, headers=account["auth"]
    )
    r = client.patch(
        f"/auth/devices/{first}",
        json={"name": "MAO7", "os": "Windows 11"},
        headers=account["auth"],
    )
    assert r.status_code == 200, r.text
    got = {d["code"]: d for d in r.json()["devices"]}
    assert got[first]["name"] == "MAO7"
    assert got[first]["os"] == "Windows 11"
    assert got[second]["key"] == KEY_B

    r = client.delete(f"/auth/devices/{first}", headers=account["auth"])
    assert r.status_code == 200, r.text
    assert [d["code"] for d in r.json()["devices"]] == [second]


def test_patch_and_delete_of_unknown_device(client, account):
    code = new_code()
    r = client.patch(f"/auth/devices/{code}", json={"name": "x"}, headers=account["auth"])
    assert r.status_code == 403
    assert r.json()["error"]["code"] == "device_not_in_account"

    r = client.delete(f"/auth/devices/{code}", headers=account["auth"])
    assert r.status_code == 403


def test_add_device_twice_is_a_no_op(client, account):
    code = new_code()
    client.post("/auth/devices", json={"code": code, "key": KEY_A}, headers=account["auth"])
    r = client.post("/auth/devices", json={"code": code, "key": KEY_A}, headers=account["auth"])
    assert r.status_code == 200
    assert [d["code"] for d in r.json()["devices"]] == [code]


def test_device_of_another_account_is_refused(client, account):
    other = _register(client)
    code = new_code()
    client.post("/auth/devices", json={"code": code}, headers=other["auth"])

    r = client.post("/auth/devices", json={"code": code}, headers=account["auth"])
    assert r.status_code == 409
    assert r.json()["error"]["code"] == "device_taken"


# ── 校验：坏数据要报错，不能静默丢 ──


@pytest.mark.parametrize("code", ["", "12", "012345", "12345a", "1234567", "12 34 56"])
def test_bad_device_code_is_rejected(client, account, code):
    r = client.post("/auth/devices", json={"code": code}, headers=account["auth"])
    assert r.status_code == 400, r.text
    assert r.json()["error"]["code"] == "bad_device"
    assert get_devices(client, account)["devices"] == []


def test_code_with_surrounding_spaces_is_accepted(client, account):
    code = new_code()
    r = client.post("/auth/devices", json={"code": f"  {code} "}, headers=account["auth"])
    assert r.status_code == 200, r.text
    assert [d["code"] for d in r.json()["devices"]] == [code]


# ── 整表替换已经没了 ──


def test_full_list_replace_is_gone(client, account):
    """`PUT /auth/devices` 删了：它就是"读全量 → 本地改 → 写全量"丢设备的根源。

    要整表同步就逐台 `POST` / `DELETE`。
    """
    r = client.put(
        "/auth/devices", json={"devices": [{"code": new_code()}]}, headers=account["auth"]
    )
    assert r.status_code == 405
    assert get_devices(client, account)["devices"] == []


# ── 心跳带名字 + 合并落盘 ──


def test_heartbeat_updates_name_and_online(client, account):
    code = new_code()
    client.post("/auth/devices", json={"code": code}, headers=account["auth"])
    r = client.post(
        "/auth/heartbeat",
        json={"code": code, "name": "NEW-NAME", "os": "Windows 11 Pro"},
        headers=account["auth"],
    )
    assert r.status_code == 200, r.text
    got = next(d for d in r.json()["devices"] if d["code"] == code)
    assert got["name"] == "NEW-NAME"
    assert got["os"] == "Windows 11 Pro"
    assert got["online"] is True


def test_heartbeat_is_deferred_until_flush(client, account):
    """心跳只记账：到落盘时机（或显式 flush）之前不写文件"""
    code = new_code()
    client.post("/auth/devices", json={"code": code}, headers=account["auth"])
    store.flush()  # 把别的用例留下的待落盘改动清掉
    assert store.flush() is False
    before = store.path.read_text(encoding="utf-8")

    client.post(
        "/auth/heartbeat", json={"code": code, "name": "DEFERRED"}, headers=account["auth"]
    )
    assert store.path.read_text(encoding="utf-8") == before, "心跳不该立刻写整个账号文件"

    assert store.flush() is True
    assert "DEFERRED" in store.path.read_text(encoding="utf-8")


def test_heartbeat_of_unknown_code_adds_it(client, account):
    """旧客户端没登记过也能靠心跳出现（保留原来的行为）"""
    code = new_code()
    r = client.post("/auth/heartbeat", json={"code": code}, headers=account["auth"])
    assert r.status_code == 200
    assert [d["code"] for d in r.json()["devices"]] == [code]


# ── WebSocket ──


def test_ws_accepts_bearer_header_and_pushes_changed_to_new_clients(client, account):
    code = new_code()
    with client.websocket_connect("/auth/ws", headers=account["auth"]) as ws:
        # 连上先给一份全量（新老客户端都这样）
        assert ws.receive_json()["type"] == "devices"

        ws.send_json(
            {"type": "hello", "code": code, "name": "MAO7", "os": "Windows 11", "proto": 2}
        )
        # 新客户端只收一条"变了"，自己去 HTTP 拉全量
        assert ws.receive_json() == {"type": "changed", "reason": "hello"}

        ws.send_json({"type": "ping"})
        assert ws.receive_json() == {"type": "pong"}

    # 报到过的码确实进了账号，名字也记下了
    got = {d["code"]: d for d in get_devices(client, account)["devices"]}
    assert got[code]["name"] == "MAO7"


def test_ws_legacy_client_still_gets_full_lists(client, account):
    code = new_code()
    with client.websocket_connect(f"/auth/ws?token={account['token']}") as ws:
        assert ws.receive_json()["type"] == "devices"
        ws.send_json({"type": "hello", "code": code, "name": "OLD", "os": "Windows"})
        msg = ws.receive_json()
        assert msg["type"] == "devices"
        assert any(d["code"] == code and d["name"] == "OLD" for d in msg["devices"])


def test_ws_two_devices_see_each_other(client, account):
    """A 报到之后，B（新客户端）收到 changed，去 HTTP 拉就能看到 A"""
    a_code, b_code = new_code(), new_code()
    with client.websocket_connect("/auth/ws", headers=account["auth"]) as a:
        a.receive_json()
        a.send_json(
            {"type": "hello", "code": a_code, "name": "A-PC", "os": "Windows", "proto": 2}
        )
        assert a.receive_json()["type"] == "changed"

        with client.websocket_connect("/auth/ws", headers=account["auth"]) as b:
            b.receive_json()
            b.send_json(
                {"type": "hello", "code": b_code, "name": "B-PC", "os": "Windows", "proto": 2}
            )
            assert b.receive_json()["type"] == "changed"
            # A 也收到了（它也是新客户端，同样只收 changed）
            assert a.receive_json()["type"] == "changed"

            codes = {d["code"] for d in get_devices(client, account)["devices"]}
            assert {a_code, b_code} <= codes


def test_ws_rejects_a_bad_token(client):
    with pytest.raises((WebSocketDisconnect, RuntimeError)):
        with client.websocket_connect("/auth/ws?token=not-a-real-token") as ws:
            ws.receive_json()


def test_ws_rejects_an_oversized_frame(client, account):
    code = new_code()
    with client.websocket_connect("/auth/ws", headers=account["auth"]) as ws:
        ws.receive_json()
        ws.send_json({"type": "hello", "code": code, "name": "MAO7", "proto": 2})
        assert ws.receive_json()["type"] == "changed"
        # 一帧几 MB：服务关掉连接（4413），而不是读进内存再解析
        ws.send_text("x" * (5 * 1024 * 1024))
        with pytest.raises((WebSocketDisconnect, RuntimeError)):
            ws.receive_json()
