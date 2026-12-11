# Nife Remote 微信小程序（`miniapp`）

手机端配套：**微信一键登录**（账号由 openid 唯一决定）→ **微信扫电脑上的小程序码，直接打开小程序确认登录** → 查看同一微信账号下的设备 → **点设备直接在手机里控制**（web-view 打开独立的手机控制页，只做远程控制，不含文件 / 端口转发）。

服务端接口见 [`server/auth/README.md`](../server/auth/README.md) 的“微信小程序码登录”。小程序只调用账号服务，不参与画面 / 键鼠中转。

**线上部署步骤见 [`docs/deploy-miniapp-web.zh-CN.md`](../docs/deploy-miniapp-web.zh-CN.md)。**

```
miniapp/
├── app.js / app.json / app.wxss
├── config.js              # 账号服务地址、mock 联调开关
├── project.config.json    # AppID：wxecc4ad8e088ff546
├── utils/api.js           # 账号服务调用
├── components/navbar/     # 自定义导航栏（状态栏、微信胶囊避让、返回）
└── pages/
    ├── login/             # 微信一键登录（手动打开小程序时）
    ├── scan/              # 小程序码打开的“确认登录”页（scene = ticket）
    ├── home/              # 我的设备
    └── control/           # web-view：独立的手机控制页 /mobile.html（不含文件 / 端口转发）
```

登录 / 确认登录 / 我的设备使用自定义 navbar；`control` 页保留原生导航栏，避免挡住 web-view。

## 1. 配置

### 账号服务地址

编辑 `config.js`：

```js
BASE_URL: "https://nife-remote-auth.yoobit.cn",   // server/auth 的地址（本地联调改成 http://127.0.0.1:8080）
```

正式发布时，还要在小程序后台 **开发管理 → 开发设置 → 服务器域名 → request 合法域名** 里加上这个域名。
换 AppID 后，request / 业务域名都要在新 AppID 下重新配置。
`project.config.json` 已经设置 `urlCheck: false`，方便本地用 IP / 本地端口调试。

### AppID

`project.config.json` 里的 `appid` 已经设为 `wxecc4ad8e088ff546`，服务端也用同一个 AppID：

```bash
# server/auth 的环境变量（仓库根 .env）
NIFE_REMOTE_AUTH_WX_APPID=wxecc4ad8e088ff546
NIFE_REMOTE_AUTH_WX_SECRET=<只在服务器 .env 里填>
NIFE_REMOTE_AUTH_WX_MOCK=0
```

服务端 AppSecret **只放在服务器上**，不要写进小程序代码（小程序里只有 AppID 本来就是公开的）。

## 2. 本地跑通（mock 微信，不联网）

1. 启动账号服务：

   ```bash
   cd server/auth
   NIFE_REMOTE_AUTH_DATA=./data NIFE_REMOTE_AUTH_WX_MOCK=1 \
     uvicorn app.main:app --port 8080 --reload
   ```

2. `config.js` 里：

   ```js
   BASE_URL: "http://127.0.0.1:8080",
   MOCK_OPENID: "alice",   // 固定 mock 身份，反复登录还是同一个账号；生产必须留空
   ```

3. 微信开发者工具导入本目录（使用 `wxecc4ad8e088ff546`；本地 mock 时服务端设 `NIFE_REMOTE_AUTH_WX_MOCK=1`，`config.js` 的 `MOCK_OPENID` 可固定测试身份）。
4. mock 模式只用于跑通账号接口，**不会生成可扫的真实小程序码**。要联调“扫码 → 小程序确认”这条链路，需要：
   - 服务端填真实 AppID / Secret，设 `NIFE_REMOTE_AUTH_WX_MOCK=0`；
   - 设 `NIFE_REMOTE_AUTH_WX_CODE_ENV=develop`、`NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH=0`（发布前调试）；
   - 微信开发者工具用同一个 AppID 打开本目录，点“预览 / 真机调试”；
   - 电脑登录页会显示微信小程序码，用**有该小程序开发权限的微信**扫，打开开发版确认页。

> 服务端默认 `NIFE_REMOTE_AUTH_WX_MOCK=1` 时不会请求微信，openid 由 code 派生。
> 不填 `MOCK_OPENID` 的话，每次 `wx.login()` 的 code 都不同，mock 下会被当成不同用户；
> 也可以直接用 `curl` 传 `"code":"mock-openid:alice"` 调接口做联调。

## 3. 小程序码登录流程

```text
电脑（桌面客户端）                  账号服务                         微信 / 小程序
  POST /auth/qr                     │                                  │
  ← {ticket, image}                 │  getwxacodeunlimit(scene=ticket) │
  显示小程序码，轮询 GET /auth/qr/<t> │                                  │
                                    │        微信扫码，直接打开小程序     │
                                    │ ◀── POST /auth/qr/<t>/scan ────── │ pages/scan/scan
                                    │     → {client:"MAO7"}            │ 页面显示“确认在 MAO7 上登录”
                                    │ ◀── /confirm {code} ───────────── │ 用户点“确认登录”
                                    │   code → openid → 账号            │
                                    │   → 电脑轮询结果带 token           │
  ← {state:"confirmed", token,user} │                                  │
  之后 /auth/devices、/auth/ws       │                                  │
```

- 小程序码由服务端用微信 `getwxacodeunlimit` 生成，`scene` 就是 32 字符的登录票据；
  扫码后微信直接打开 `pages/scan/scan`，**不需要**先打开小程序再点“扫码”。
- `pages/scan/scan` 的 `onLoad(options.scene)` 拿到票据，先调 `/scan` 让电脑显示“已扫码”，
  用户点确认后再 `wx.login()` 拿新 code 调 `/confirm`。
- `content` 仍保留给旧客户端 / 旧小程序做二维码兜底；新客户端只显示服务端返回的 `image`。
- `code` 是 `wx.login()` 的一次性凭证，**登录和确认各要一个新的**；小程序里已经封装好。
- 账号由 openid 决定：同一个微信账号在任何手机上登录，看到的设备列表都是同一份；
  电脑通过 `/auth/ws` 报到时控制码自动绑到这个账号。

## 4. 接口一览（小程序用到的）

| 方法 | 路径 | 用途 |
| --- | --- | --- |
| `POST` | `/auth/wx/login` | 微信一键登录：`{code}` → `{token, user}` |
| `POST` | `/auth/qr/<ticket>/scan` | 小程序码打开后，通知电脑“已扫码” |
| `POST` | `/auth/qr/<ticket>/confirm` | 用户确认后 `{code}` 登录，返回 `{token, user}` |
| `POST` | `/auth/qr/<ticket>/cancel` | 用户取消 |
| `GET` | `/auth/devices` | 本账号设备（`Bearer token`） |
| `GET` | `/auth/me` | 凭证还有效吗 |
| `POST` | `/auth/logout` | 退出登录 |
| `POST` | `/auth/web/launch` | 拿手机控制页的启动链接：`{code}` → `{url}` |

错误统一是 `{"error": {"code": "...", "message": "..."}}`，`utils/api.js` 会把常见 code 翻成中文提示。

## 5. 手机控制（web-view）

小程序不自己解码 H.264 / HEVC / AV1，也不重新实现一遍输入和重连：点设备后向账号服务要一个短期链接，
用 `<web-view>` 打开**独立的手机控制页** `/mobile.html`（和桌面网页控制台 `index.html` 分开，只有一个远程会话，
没有账号管理、文件传输、端口转发）。画面解码（WebCodecs）、触摸鼠标、软键盘、配对码和掉线重连都在这个页面里；
小程序只负责登录、设备列表和把它装进手机。

```text
小程序（设备列表）                  账号服务                     手机控制页（web-view）
  POST /auth/web/launch {code}  →  验设备属于当前账号            
  ← {url}                           签一次性令牌（HMAC，120 秒）
  wx.navigateTo(web-view)  ──────────────────────────────────▶  GET /launch?token=…&code=…
                                                                  验令牌 → 发 Cookie → 跳 /mobile.html?session=…&mobile=1
                                                                  自动连设备（同账号自动信任网页控制台；失败才回退配对码）
```

### 需要配置什么

1. **手机控制页**由 `client/web` 服务托管（页面是 `mobile.html`，只用它的 WebSocket 控制端；不是桌面网页控制台那张页面）。按 [`client/web/.env.example`](../client/web/.env.example) 部署，并设置：

   ```bash
   # client/web/.env
   NIFE_REMOTE_LAUNCH_SECRET=<和账号服务同一个长随机串>
   # NIFE_REMOTE_WEB_PASSWORD=...  # 可保留；手机用启动令牌，不走 Basic 密码
   ```

2. **账号服务**（仓库根 `.env`）：

   ```bash
   NIFE_REMOTE_AUTH_WEB_URL=https://nife-miniapp-web.yoobit.cn
   NIFE_REMOTE_LAUNCH_SECRET=<和手机页 .env 完全一致>
   NIFE_REMOTE_AUTH_LAUNCH_TTL=120
   ```

3. **小程序后台**：
   - **业务域名（web-view）** 加上 `nife-miniapp-web.yoobit.cn`（不是 request 合法域名）；
   - 该域名必须是手机信任的 **HTTPS** 证书（自签名不行），通常用 Caddy / nginx 反代手机控制页；
   - `config.js` 的 `BASE_URL` 仍指向账号服务。

4. **配对**：手机控制页的控制端身份是所有标签页 / 所有手机共用的，所以第一次手机控制时，
   正常情况下账号服务会先登记网页控制台公钥，电脑自动信任，不用配对；只有登记失败 / 换了网页控制台身份时，才需要在 web-view 里输入电脑“远程协助”页的 6 位配对码。

> 手机控制页依赖浏览器的 **WebCodecs** 解码 H.264（iOS 16.4+ / 较新的 Android WebView 支持）。
> 如果手机打开后显示“浏览器不支持”，升级系统或改用桌面版 / 浏览器控制台。
> 本地调试 web-view 需要 HTTPS + 业务域名，可以先用 `nifetun` / Caddy 暴露手机控制页。

### 手机端体验

- 单指拖动 = 鼠标拖动，轻点 = 左键；远程画面区域已禁止页面滚动；
- 右下角“键盘”按钮：输入文字发送到远端，另有 Esc / Tab / 回车 / 退格 / 方向键 / 复制粘贴 / Alt+Tab 等常用键；
- 画面、声音、画质、剪贴板、全屏在手机控制页的“控制中心”里，和桌面版一致。
