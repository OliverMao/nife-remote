"""小程序码（getwxacodeunlimit）的单元测试：用 httpx.MockTransport，不访问微信。"""

from __future__ import annotations

import asyncio
import json

import httpx
import pytest

from app.wechat import WeChatError, clear_token_cache, mini_program_code


def test_mini_program_code_uses_scene_page_and_caches_token() -> None:
    clear_token_cache()
    token_calls = 0
    code_calls: list[dict] = []

    def handler(request: httpx.Request) -> httpx.Response:
        nonlocal token_calls
        if request.url.path == "/cgi-bin/token":
            token_calls += 1
            return httpx.Response(200, json={"access_token": "test-token", "expires_in": 7200})
        if request.url.path == "/wxa/getwxacodeunlimit":
            assert request.url.params["access_token"] == "test-token"
            code_calls.append(json.loads(request.content))
            return httpx.Response(
                200,
                content=b"\x89PNG\r\n\x1a\nfake",
                headers={"content-type": "image/png"},
            )
        return httpx.Response(404)

    transport = httpx.MockTransport(handler)

    async def run() -> None:
        first = await mini_program_code("a" * 32, appid="wx_test_code", secret="s", transport=transport)
        assert first.image.startswith(b"\x89PNG")
        assert first.content_type == "image/png"
        # 第二张码复用 access_token 缓存
        await mini_program_code("b" * 32, appid="wx_test_code", secret="s", transport=transport)

    asyncio.run(run())
    assert token_calls == 1
    assert [c["scene"] for c in code_calls] == ["a" * 32, "b" * 32]
    assert code_calls[0]["page"] == "pages/scan/scan"
    assert code_calls[0]["check_path"] is True
    assert code_calls[0]["env_version"] == "release"


def test_mini_program_code_maps_invalid_page_error() -> None:
    clear_token_cache()

    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/cgi-bin/token":
            return httpx.Response(200, json={"access_token": "test-token", "expires_in": 7200})
        return httpx.Response(
            200,
            json={"errcode": 41030, "errmsg": "invalid page"},
            headers={"content-type": "application/json"},
        )

    async def run() -> None:
        with pytest.raises(WeChatError) as info:
            await mini_program_code("a" * 32, appid="wx_test_page", secret="s", transport=httpx.MockTransport(handler))
        assert info.value.code == "wx_code_page_invalid"

    asyncio.run(run())


def test_invalid_app_secret_is_reported() -> None:
    clear_token_cache()

    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"errcode": 40125, "errmsg": "invalid appsecret"})

    async def run() -> None:
        with pytest.raises(WeChatError) as info:
            await mini_program_code(
                "a" * 32,
                appid="wx_test_secret",
                secret="wrong",
                transport=httpx.MockTransport(handler),
            )
        assert info.value.code == "wx_credentials_invalid"

    asyncio.run(run())
