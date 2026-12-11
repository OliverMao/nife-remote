# 账号服务（`server/auth`）

FastAPI + 一个 JSON 文件（`accounts.json`）的账号服务：微信小程序码登录、注册、登录、退出、账号信息、"本账号设备"列表。
**它不参与任何画面 / 键鼠中转**——那部分是 `server/core`（Rust + QUIC）。两个服务独立部署，账号服务挂了不影响远程控制本身。

手机 web-view 的线上部署（域名、Caddy、镜像、微信业务域名）见[部署文档](../../docs/deploy-miniapp-web.zh-CN.md)。

```
server/
├── core/        # 中转服务器（Rust + QUIC），原来就在这里的代码，只是挪进了 core/
│   ├── Cargo.toml
│   ├── Dockerfile
│   └── src/
└── auth/        # 账号服务（Python + FastAPI）
    ├── app/
    │   ├── main.py       # 路由
    │   ├── store.py      # accounts.json 的读写（原子写），密码 / 微信 openid 账号
    │   ├── qrlogin.py    # 扫码登录的一次性票据（内存，120 秒）
    │   ├── launch.py     # 手机控制的一次性启动令牌（HMAC，网页控制台验）
    │   ├── wechat.py     # 小程序 code → openid（可 mock，不联网）
    │   ├── security.py   # PBKDF2 密码摘要、登录凭证
    │   └── settings.py   # 环境变量
    ├── tests/
    └── Dockerfile
```

## 接口

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/relay` | `{relay: {host, port, fingerprint}}`：**中转服务器由这里分配**，客户端只填账号服务地址 |
| `GET` | `/health` | `{ok, version, users, registration, relay, features, wechat}` |
| `POST` | `/auth/register` | `{name, password}` → `{token, user}`（账号密码注册，保留给旧客户端） |
| `POST` | `/auth/login` | `{name, password}` → `{token, user}`；微信账号没有密码，会返回 `no_password` |
| `POST` | `/auth/wx/login` | `{code, nickname?}` → `{token, user}`：小程序直接登录（`wx.login` 的 code 换 openid） |
| `POST` | `/auth/qr` | 申请登录票据并生成**微信小程序码** `{name?}` → `{ticket, content, image, imageError?, expiresAt, ttl}` |
| `GET` | `/auth/qr/<ticket>` | 轮询：`pending` / `scanned` / `confirmed` / `canceled` / `expired`；`confirmed` 带 `{token, user}` |
| `POST` | `/auth/qr/<ticket>/scan` | 小程序打开小程序码 → `{state: "scanned", client?}` |
| `POST` | `/auth/qr/<ticket>/confirm` | `{code, nickname?}` → `{state: "confirmed", token, user}` |
| `POST` | `/auth/qr/<ticket>/cancel` | 取消这次登录 → `{state: "canceled"}` |
| `POST` | `/auth/web/launch` | `Bearer <token>` `{code}` → `{url, expiresAt, signed}`：手机控制页的启动链接 |
| `POST` | `/auth/logout` | `Bearer <token>` → `{ok:true}` |
| `GET` | `/auth/me` | `Bearer <token>` → `{user}`（含 `controllers`、`deviceInfo`：网页控制台等额外受信控制端公钥、每台设备的名字和系统） |
| `GET` | `/auth/devices` | `Bearer <token>` → `{devices:[{code, key, name, os, online}]}` |
| `POST` | `/auth/devices` | `Bearer <token>` `{code, key?}` → 登记**这一台**（不动账号里其它设备） |
| `PATCH` | `/auth/devices/<code>` | `Bearer <token>` `{key?, name?, os?}` → 改这一台；不在账号里返回 403 |
| `DELETE` | `/auth/devices/<code>` | `Bearer <token>` → 移除这一台（它下次登录还会自己登记回来） |
| `POST` | `/auth/password` | `Bearer <token>` `{old_password, new_password}` → `{ok, token}`；微信账号 `old_password` 传空 |
| `POST` | `/auth/heartbeat` | `Bearer <token>` `{code, name?, os?}` → 设备报到（每 30 秒），带上名字就顺便更新名字 |
| `WS` | `/auth/ws` | 设备常连接：凭证走 `Authorization: Bearer <token>`（旧客户端仍可用 `?token=`）。新客户端（`hello` 带 `proto:2`）只收 `{"type":"changed"}`，自己去 `GET /auth/devices` 拉全量；旧客户端仍然收全量列表 |

错误统一是 `{"error": {"code": "...", "message": "..."}}`：

| 状态码 | code | 什么时候 |
| --- | --- | --- |
| 400 | `bad_name` / `bad_password` / `name_taken` / `too_many_users` / `no_password` / `bad_device` | 注册参数不对、重名、用密码登录一个微信账号、设备ID不对 |
| 401 | `wrong_password` / `bad_token` | 密码不对、凭证过期或被作废 |
| 403 | `closed` / `device_not_in_account` | 关闭注册 / 不是当前账号下的设备 |
| 404 | `no_such_user` / `qr_not_found` | 登录不存在的账号、票据不存在 |
| 409 | `qr_used` / `qr_canceled` / `qr_busy` / `device_taken` | 票据已经确认 / 已取消 / 正在确认；控制码属于别的账号（得先由那个账号删掉） |
| 410 | `qr_expired` | 小程序码超过 `NIFE_REMOTE_AUTH_QR_TTL` 秒 |
| 429 | `too_many_attempts` / `too_many_tickets` | 同一 IP 一分钟内失败 10 次 / 申请票据太频繁 |
| 502/503 | `wx_unavailable` / `wx_not_configured` / `wx_code_page_invalid` / `wx_code_failed` / `web_not_configured` | 微信接口不可用 / 没配 AppID、AppSecret / 小程序页面未发布 / 小程序码生成失败 / 没配网页控制台地址 |

## 微信小程序码登录

桌面端不再需要账号密码：申请票据 → 服务端生成**微信小程序码** → 电脑轮询；微信扫码直接打开小程序
`pages/scan/scan`，用户确认后桌面端拿到登录凭证。**账号由微信 openid 唯一决定**：同一个微信用户扫码
永远回到同一个账号，设备（控制码）通过 `/auth/ws` 报到时绑在这个账号下（见 `store.claim_device`）。

```text
桌面端                         账号服务                              微信
  │  POST /auth/qr              │                                   │
  │ ──────────────────────────▶ │  ticket = 32 字符随机串            │
  │                             │  getwxacodeunlimit(scene=ticket)  │
  │  {ticket, image, …}         │ ◀──────────────────────────────── │ 小程序码 PNG
  │  显示小程序码，轮询          │                                   │
  │  GET /auth/qr/<ticket>      │                                   │
  │                             │      微信扫码，直接打开小程序       │
  │                             │ ◀── POST /auth/qr/<t>/scan ─────── │ pages/scan/scan
  │                             │ ◀── POST /auth/qr/<t>/confirm ──── │ wx.login 的新 code + 用户点确认
  │                             │  jscode2session → openid          │
  │                             │  找/建账号 → 发 token             │
  │ ◀── {state:"confirmed",     │                                   │
  │      token, user}           │                                   │
  │  Bearer token 调 /auth/devices、连 /auth/ws，控制码自动绑到账号 │
```

* 票据是 32 个 base64url 字符（192 位随机），正好是微信小程序码 `scene` 的上限；有效期
  `NIFE_REMOTE_AUTH_QR_TTL`（默认 120 秒）。票据只在内存里，账号服务只有一个 worker，重启后重新申请即可。
* `/auth/qr` 会调微信 `getwxacodeunlimit`，`page` 默认 `pages/scan/scan`，`scene` 就是 ticket。
  小程序必须已经发布包含该页面的版本；否则接口返回 `image` 为空、`imageError=wx_code_page_invalid`，
  但保留旧字段 `content` 给旧客户端兜底，不会把整个登录接口弄挂。
* `content` 默认是 `niferemote://login/<ticket>`；配了 `NIFE_REMOTE_AUTH_PUBLIC_URL` 就是
  `https://…/auth/qr/<ticket>`。新客户端不再画它，只显示 `image`。
* `code` 是 `wx.login()` 的一次性凭证，**每次确认都要新 code**；服务端只保存 openid / unionid，
  不保存 `session_key`。

小程序侧最小调用（`pages/scan/scan` 由小程序码直接打开）：

```js
const BASE = "https://relay.example.com";

Page({
  onLoad(options) {
    // 小程序码的 scene 就是登录票据；微信可能做一次 URL 编码
    this.ticket = decodeURIComponent(options.scene || "");
    wx.request({ url: `${BASE}/auth/qr/${this.ticket}/scan`, method: "POST" });
  },
  confirm() {
    wx.login({
      success: ({ code }) => {
        wx.request({
          url: `${BASE}/auth/qr/${this.ticket}/confirm`,
          method: "POST",
          data: { code, nickname: "可选的微信昵称" },
          success: ({ data }) => {
            // data.token 也可以给小程序自己用（查设备列表等）
            wx.setStorageSync("token", data.token);
          },
        });
      },
    });
  },
});
```

> 小程序码不是本地生成的二维码，必须用微信 `getwxacodeunlimit` 生成。上线前先发布带
> `pages/scan/scan` 的小程序版本；本地调试可把 `NIFE_REMOTE_AUTH_WX_CODE_ENV=develop`、
> `NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH=0`，用开发者账号测试。

### 微信配置（当前是占位 mock）

`app/settings.py` 里 AppID / AppSecret 的默认值是占位值：

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `NIFE_REMOTE_AUTH_WX_APPID` | `wx0000000000000000` | 小程序 AppID |
| `NIFE_REMOTE_AUTH_WX_SECRET` | `mock-wechat-secret-replace-me` | 小程序 AppSecret（**不要提交真实值**） |
| `NIFE_REMOTE_AUTH_WX_MOCK` | 密钥以 `mock` 开头时为 `1` | `1` 不请求微信，openid 由 code 的 SHA-256 派生；`0` 才调真实的 `jscode2session`；不设 / 空 = 自动判断 |
| `NIFE_REMOTE_AUTH_QR_TTL` | `120` | 小程序码 / 票据有效期（秒） |
| `NIFE_REMOTE_AUTH_QR_PER_MINUTE` | `30` | 同一 IP 每分钟最多申请几个票据 |
| `NIFE_REMOTE_AUTH_WX_CODE_PAGE` | `pages/scan/scan` | 小程序码打开的页面（必须在已发布版本里） |
| `NIFE_REMOTE_AUTH_WX_CODE_ENV` | `release` | `release` / `trial` / `develop` |
| `NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH` | `1` | 微信是否校验页面存在；发布前调试可设 `0` |
| `NIFE_REMOTE_AUTH_WX_CODE_WIDTH` | `430` | 小程序码宽度（280–1280） |
| `NIFE_REMOTE_AUTH_PUBLIC_URL` | 空 | 旧二维码内容里的服务地址 |

mock 模式下测试不同用户：把 `code` 传成 `mock-openid:alice` / `mock-openid:bob` 即可（只在 mock 时生效）。
启动日志会明确打印 `WeChat sign-in is in MOCK mode`。上线时填真实 AppID / Secret（不设 `NIFE_REMOTE_AUTH_WX_MOCK`，
密钥不以 `mock` 开头就会自动走真实接口；也可以显式设 `=0`）；
注意 mock 的 openid 和真实微信的 openid 对不上，切换后老 mock 账号不会被认领（会新建账号）。

## 手机控制（小程序 web-view）

小程序不自己实现视频解码，也不复用桌面网页控制台那张管理页：手机端是一个**独立的 `/mobile.html`**，
只有远程控制（触摸鼠标、软键盘、声音、画质），没有账号管理、文件传输、端口转发。

1. 小程序在设备列表里点一台设备，调 `POST /auth/web/launch {code}`；
2. 账号服务确认这台设备属于当前账号，返回一个短期、一次性的启动链接；
   - 配了 `NIFE_REMOTE_LAUNCH_SECRET`：`https://<web>/launch?token=…&code=…`，
     令牌是 HMAC-SHA256 签名（格式见 `app/launch.py`），服务验证后发 2 小时 Cookie 并跳到
     `/mobile.html`（页面免登录）；
   - 没配密钥：直接返回 `https://<web>/mobile.html?session=…&mobile=1`，只适合网页控制台本身不设密码的部署；
3. 发链接前账号服务读取网页控制台的公开控制端公钥（`GET {web}/controller-key`），登记到当前账号并推给在线设备；
   同账号的桌面被控端会自动信任它，手机首次控制通常不用配对码。只有读取失败 / 网页控制台换了身份时才回退配对码。

需要的配置：

| 环境变量 | 说明 |
| --- | --- |
| `NIFE_REMOTE_AUTH_WEB_URL` | 手机控制页的 HTTPS 地址，例如 `https://nife-miniapp-web.yoobit.cn`；空 = 小程序只能确认登录和看设备列表 |
| `NIFE_REMOTE_LAUNCH_SECRET` | 账号服务和 `client/web`（负责托管 `/mobile.html` 和 WebSocket）填同一个长随机串；`openssl rand -hex 32` |
| `NIFE_REMOTE_AUTH_LAUNCH_TTL` | 启动链接有效期，默认 120 秒 |

`client/web` 那边要设同样的 `NIFE_REMOTE_LAUNCH_SECRET`；小程序后台还要把这个域名配成 **业务域名（web-view）**，
并且证书必须是手机信任的 HTTPS（自签名证书不行）。手机控制页的控制端身份是所有标签页 / 所有手机共用的，
如果自动信任失败，才需要在手机控制页输入一次配对码；之后电脑也会记住这个网页控制台。

## 存储

`accounts.json`（`NIFE_REMOTE_AUTH_DB`，默认 `/data/accounts.json`）：

```json
{
  "version": 1,
  "users": [{ "id": "u…", "name": "mao", "name_lower": "mao", "salt": "…", "hash": "…", "rounds": 200000, "createdAt": 1731000000, "devices": ["260778"], "openid": "o…", "unionid": "u…", "nickname": "微信昵称" }],
  "tokens": [{ "token": "…", "userId": "u…", "createdAt": 1731000000, "expiresAt": 1733593000 }]
}
```

- 密码用 PBKDF2-HMAC-SHA256 + 每账号 16 字节随机盐，只存摘要；迭代次数写在账号里，以后调大时老账号登录成功会自动升级
- 微信账号的 `salt` / `hash` / `rounds` 为空（没有密码），唯一依据是 `openid`；`nickname` 只用于显示，内部 `name` 是自动生成的 `wx_…`
- 同一个 openid → 同一个账号 → 同一份设备列表；密码账号的 `openid` 为空，两种账号可以共存
- 微信账号也可以通过 `POST /auth/password` 设置密码（`old_password` 传空），之后两种方式都能登录
- 登录凭证是 32 字节随机串，服务端存一份，可以随时作废（退出登录）；过期时间默认 30 天
- 写文件是原子的（`.tmp` → `os.replace`），权限 `0600`；读坏了当"没有账号"，服务照常起来
- 账号量小（默认上限 1000），一次读写整个文件足够快；备份就是 `cp accounts.json`
- **只能跑 1 个 worker**（`--workers 1`）：多进程会互相覆盖文件

## 本地跑

```bash
cd server/auth
python -m pip install -r requirements-dev.txt
NIFE_REMOTE_AUTH_DATA=./data uvicorn app.main:app --port 8080 --reload
curl -s localhost:8080/health
```

## 容器

账号服务是**仓库根 `docker-compose.yml` 里的一个 service**，和中转服务器共用同一份 `.env`、同一个 `docker compose up -d`：

```bash
# 部署机（仓库根目录）
cp .env.example .env      # NIFE_REMOTE_IMAGE 和 NIFE_REMOTE_AUTH_IMAGE 都在这里
docker compose pull && docker compose up -d
curl -s localhost:8080/health

# 只跑账号服务
docker compose up -d nife-remote-auth

# 不想用账号服务：把 compose 里的 nife-remote-auth 整段注释掉（或只 up 中转服务器）即可

# 构建镜像（构建机，仓库根目录）
docker build --network=host -f server/auth/Dockerfile -t <registry>/nife-remote-auth:0.0.3 server/auth
docker push <registry>/nife-remote-auth:0.0.3
```

数据在仓库根目录的 `data/auth/accounts.json`（挂到容器的 `/data`）。

对外建议放在 HTTPS 反向代理后面（Caddy：`handle /auth/* { reverse_proxy 127.0.0.1:8080 }`、`handle /health { reverse_proxy 127.0.0.1:8080 }`）。

## 客户端怎么用

桌面端的账号命令（`client/src-tauri/src/accounts.rs`）就是调这些接口，地址依次取：

1. 环境变量 `NIFE_REMOTE_AUTH`（例如 `https://relay.example.com`）
2. 构建时编进去的默认值（`option_env!("NIFE_REMOTE_AUTH")`）
3. `http://127.0.0.1:8080`（本机调试）

登录凭证存在本机 `session.json`（和 `config.toml` 同目录，权限 600），密码从不上传后再落盘。
