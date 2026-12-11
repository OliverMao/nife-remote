# 手机 web-view 部署（`nife-miniapp-web.yoobit.cn`）

这份文档只讲**微信小程序手机控制页**的部署。它不是一个新服务，而是：

- 页面：`client/mobile.html` + `client/src/mobile.tsx`（独立的手机控制页，不含管理界面、文件传输、端口转发）
- 托管：`client/web` 镜像（`/mobile.html` + `/ws` + `/launch`）
- 账号 / 启动令牌 / 小程序码：`server/auth` 的 `POST /auth/web/launch`、`POST /auth/qr`
- 小程序入口：`miniapp/pages/scan`（小程序码确认登录）、`miniapp/pages/control`（`<web-view>`）

当前线上使用：

| 用途 | 地址 / 位置 |
| --- | --- |
| 账号服务（微信登录、设备列表） | `https://nife-remote-auth.yoobit.cn`（已有域名，不要再改） |
| 手机控制页 | `https://nife-miniapp-web.yoobit.cn` |
| 手机页服务器 | `47.251.110.139`，目录 `/root/nife-web` |
| 手机页 Caddy | `47.251.110.139:/root/caddy/Caddyfile` |
| 账号服务服务器 | `103.236.61.61`，目录 `/root/nife-remote`，SSH 端口 `21118` |
| 中转服务器 | `nife-remote-core.yoobit.cn:4433` |
| 中转证书指纹 | `c8c411fa91fd7b97d7998a6708359b0daec88958dd282e0b74841cdef8f509c8` |

## 1. 构建并推送镜像（在 WSL 里）

Docker 在 WSL 内，仓库在 `/mnt/d/a_new_project/airhand`：

```bash
wsl
cd /mnt/d/a_new_project/airhand

docker build -f client/web/Dockerfile \
  -t mirror.naig.us/nife-remote-web:0.0.3 .
docker push mirror.naig.us/nife-remote-web:0.0.3

docker build -f server/auth/Dockerfile \
  -t mirror.naig.us/nife-remote-auth:0.0.3 server/auth
docker push mirror.naig.us/nife-remote-auth:0.0.3
```

`client/web/Dockerfile` 必须把 `client/mobile.html` 一起 COPY 进前端构建阶段；漏了它，镜像里就只有原来的 `index.html`，小程序会打不开手机页。

## 2. DNS

`nife-miniapp-web.yoobit.cn` 的 A 记录指向 `47.251.110.139`（阿里云 DNS，TTL 600）：

```bash
# 可用阿里云 DNS API 或控制台；验证：
curl -s 'https://dns.alidns.com/resolve?name=nife-miniapp-web.yoobit.cn&type=A'
```

Caddy 会为这个域名自动申请 HTTPS 证书；DNS 生效前不要急着重载 Caddy。

## 3. 硅谷服务器：手机页容器

目录：`/root/nife-web`

```bash
ssh root@47.251.110.139
mkdir -p /root/nife-web/data /root/nife-web/verify
cd /root/nife-web
```

`docker-compose.yml`：

```yaml
name: nife-miniapp-web
services:
  nife-remote-web:
    image: mirror.naig.us/nife-remote-web:0.0.3
    container_name: nife-miniapp-web
    restart: unless-stopped
    ports:
      - "127.0.0.1:18080:8080"
    volumes:
      - ./data:/data
    environment:
      NIFE_REMOTE_SERVER: nife-remote-core.yoobit.cn:4433
      NIFE_REMOTE_SERVER_FP: "c8c411fa91fd7b97d7998a6708359b0daec88958dd282e0b74841cdef8f509c8"
      NIFE_REMOTE_NAME: Nife Remote Mini App
      NIFE_REMOTE_LAUNCH_SECRET: ${NIFE_REMOTE_LAUNCH_SECRET:?set in .env}
      NIFE_REMOTE_WEB_PASSWORD: ${NIFE_REMOTE_WEB_PASSWORD:?set in .env}
      NIFE_REMOTE_WEB_CERT_NAMES: nife-miniapp-web.yoobit.cn
      RUST_LOG: info
    logging:
      driver: json-file
      options:
        max-size: 10m
        max-file: "3"
```

`.env`（权限 600，**不要提交**）：

```bash
NIFE_REMOTE_LAUNCH_SECRET=<和账号服务完全一致的随机串>
NIFE_REMOTE_WEB_PASSWORD=<随机密码，Caddy 不暴露管理页，只是保护本机端口>
```

启动：

```bash
chmod 600 .env
docker compose pull
docker compose up -d
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:18080/mobile.html   # 401（需要启动 Cookie）
```

容器只绑 `127.0.0.1:18080`，对公网只通过 Caddy。

## 4. 硅谷服务器：Caddy

`/root/caddy/Caddyfile` 追加（**只代理手机页需要的路径**）：

```caddy
nife-miniapp-web.yoobit.cn {
	@wechat_verify path_regexp ^/[A-Za-z0-9_-]+\.txt$
	handle @wechat_verify {
		root * /srv/nife-verify
		file_server
	}
	handle /controller-key {
		reverse_proxy 127.0.0.1:18080
	}
	handle /ws {
		reverse_proxy 127.0.0.1:18080
	}
	handle /launch {
		reverse_proxy 127.0.0.1:18080
	}
	handle /mobile.html {
		reverse_proxy 127.0.0.1:18080
	}
	handle /assets/* {
		reverse_proxy 127.0.0.1:18080
	}
	handle /logo.png {
		reverse_proxy 127.0.0.1:18080
	}
	handle {
		respond 404
	}
}
```

注意：**不要**把 `/` 反代到容器，否则原来的桌面网页控制台（含文件传输、端口转发）会暴露。手机页只使用 `/mobile.html`、`/assets/*`、`/ws`、`/launch`。

Caddy 跑在容器里，**必须把验证文件目录挂载进去**（否则 `MP_verify_*.txt` 在容器里不存在）：

`/root/caddy/docker-compose.yml` 的 `caddy.volumes` 增加：

```yaml
      - /root/nife-web/verify:/srv/nife-verify:ro
```

挂载后在 `/root/caddy` 执行 `docker compose up -d caddy` 让挂载生效，再 `caddy reload`。

> Caddy 的 `Caddyfile` 是**单文件 bind mount**。用 `sed -i` 改会创建新 inode，容器里仍看到旧文件；
> 改完后要 `docker compose up -d --force-recreate caddy`（或直接写回原 inode）再 reload。
> 验证文件规则用 `path_regexp`，同时兼容 `MP_verify_*.txt` 和微信给的随机名字（例如 `rVYEU9rEIH.txt`）。

```bash
cp -a /root/caddy/Caddyfile /root/caddy/Caddyfile.bak.$(date +%s)
cp -a /root/caddy/docker-compose.yml /root/caddy/docker-compose.yml.bak.$(date +%s)
# 编辑后：
cd /root/caddy
docker compose exec -T caddy caddy validate --config /etc/caddy/Caddyfile
docker compose up -d caddy
docker compose exec -T caddy caddy reload --config /etc/caddy/Caddyfile

# 业务域名验证文件测试（替换成微信给的真实文件名）
echo test > /root/nife-web/verify/MP_verify_test.txt
curl -sk -w '
%{http_code}
' https://nife-miniapp-web.yoobit.cn/MP_verify_test.txt
# 微信给随机文件名时也要能访问：
echo test > /root/nife-web/verify/abc123.txt
curl -sk -w '
%{http_code}
' https://nife-miniapp-web.yoobit.cn/abc123.txt
rm -f /root/nife-web/verify/MP_verify_test.txt /root/nife-web/verify/abc123.txt
```

验证：

```bash
curl -sk -o /dev/null -w '%{http_code}\n' https://nife-miniapp-web.yoobit.cn/mobile.html  # 401
curl -sk -o /dev/null -w '%{http_code}\n' https://nife-miniapp-web.yoobit.cn/              # 404
```

## 5. 账号服务：更新 auth 容器（103.236.61.61）

```bash
ssh -p 21118 root@103.236.61.61
cd /root/nife-remote
cp -a .env .env.bak.$(date +%s)
cp -a docker-compose.yml docker-compose.yml.bak.$(date +%s)
```

`.env` 里必须包含（值不要提交仓库）：

```bash
NIFE_REMOTE_AUTH_IMAGE=mirror.naig.us/nife-remote-auth:0.0.3
NIFE_REMOTE_AUTH_WX_APPID=wxecc4ad8e088ff546
NIFE_REMOTE_AUTH_WX_SECRET=<小程序 AppSecret>
NIFE_REMOTE_AUTH_WX_MOCK=0
NIFE_REMOTE_AUTH_WEB_URL=https://nife-miniapp-web.yoobit.cn
NIFE_REMOTE_LAUNCH_SECRET=<和手机页 .env 完全一致>
NIFE_REMOTE_AUTH_LAUNCH_TTL=120
# 小程序码：页面必须已经在已发布版本里；发布前调试才用 develop / CHECK_PATH=0
NIFE_REMOTE_AUTH_WX_CODE_PAGE=pages/scan/scan
NIFE_REMOTE_AUTH_WX_CODE_ENV=release
NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH=1
NIFE_REMOTE_AUTH_WX_CODE_WIDTH=430
# 可选：把中转证书指纹固定下来
NIFE_REMOTE_AUTH_RELAY_FP=c8c411fa91fd7b97d7998a6708359b0daec88958dd282e0b74841cdef8f509c8
```

`docker-compose.yml` 的 `nife-remote-auth.environment` 需要新增：

```yaml
      NIFE_REMOTE_AUTH_WX_APPID: ${NIFE_REMOTE_AUTH_WX_APPID:-}
      NIFE_REMOTE_AUTH_WX_SECRET: ${NIFE_REMOTE_AUTH_WX_SECRET:-}
      NIFE_REMOTE_AUTH_WX_MOCK: ${NIFE_REMOTE_AUTH_WX_MOCK:-0}
      NIFE_REMOTE_AUTH_PUBLIC_URL: ${NIFE_REMOTE_AUTH_PUBLIC_URL:-}
      NIFE_REMOTE_AUTH_WEB_URL: ${NIFE_REMOTE_AUTH_WEB_URL:-}
      NIFE_REMOTE_LAUNCH_SECRET: ${NIFE_REMOTE_LAUNCH_SECRET:-}
      NIFE_REMOTE_AUTH_LAUNCH_TTL: ${NIFE_REMOTE_AUTH_LAUNCH_TTL:-120}
      NIFE_REMOTE_AUTH_WX_CODE_PAGE: ${NIFE_REMOTE_AUTH_WX_CODE_PAGE:-pages/scan/scan}
      NIFE_REMOTE_AUTH_WX_CODE_ENV: ${NIFE_REMOTE_AUTH_WX_CODE_ENV:-release}
      NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH: ${NIFE_REMOTE_AUTH_WX_CODE_CHECK_PATH:-1}
      NIFE_REMOTE_AUTH_WX_CODE_WIDTH: ${NIFE_REMOTE_AUTH_WX_CODE_WIDTH:-430}
```

然后：

```bash
chmod 600 .env
docker compose config >/dev/null
docker compose pull nife-remote-auth
docker compose up -d nife-remote-auth
curl -s http://127.0.0.1:8080/health
curl -s https://nife-remote-auth.yoobit.cn/health
```

`health.features` 应该包含 `qrLogin`、`wechat`、`webLaunch`、`miniProgramCode`，并且 `wechat.mock=false`、`wechat.appid=wxecc4ad8e088ff546`、`wechat.codePage=pages/scan/scan`。

> 不要改 `nife-remote-auth.yoobit.cn` 的域名/Caddy/ESA 配置，只更新这个容器；现有账号数据在 `/root/nife-remote/data/auth`，不要删。

## 6. 小程序配置与发布

源码已经指向：

- `miniapp/project.config.json` → `appid: wxecc4ad8e088ff546`
- `miniapp/config.js` → `BASE_URL: https://nife-remote-auth.yoobit.cn`，`MOCK_OPENID: ""`

> 换 AppID 后，`request 合法域名` / `业务域名` 是跟 AppID 走的，新 AppID 要重新配置；
> `MP_verify_*.txt` 也要用新 AppID 后台下载的那一份。

> 推荐顺序：新 AppID 配好 request / 业务域名 → 上传并发布含 `pages/scan/scan` 的小程序版本 →
> 再安装新版桌面客户端。小程序没发布前，新版客户端会显示“小程序码加载失败”（旧客户端仍可用 `content` 二维码兜底）。

微信公众平台 / 开发者工具里还需要（只能在微信侧做）：

1. **request 合法域名**：`https://nife-remote-auth.yoobit.cn`（已有域名，确认仍在列表）
2. **业务域名（web-view）**：`https://nife-miniapp-web.yoobit.cn`
   - 按微信提示下载 `MP_verify_xxxx.txt`
   - 上传到服务器 `/root/nife-web/verify/MP_verify_xxxx.txt`
   - Caddy 已经配置：`https://nife-miniapp-web.yoobit.cn/MP_verify_xxxx.txt` 返回文件内容
3. 用微信开发者工具打开 `miniapp/`，确认 AppID，点“上传”，然后在公众平台提交审核/发布。
   **这次必须发布包含 `pages/scan/scan` 的版本**，否则服务端生成小程序码会返回
   `wx_code_page_invalid`，电脑登录页只能显示“小程序码加载失败”。
4. 发布后，电脑登录页应显示微信小程序码；用微信扫，直接进入小程序的“确认登录”页，点确认即可。

小程序 AppSecret **只能放在服务器 `.env`**，不要写进 `miniapp/` 或任何前端代码。

## 7. 端到端验证

0. 电脑登录页 `POST /auth/qr` 返回的 `image` 应该是 `data:image/png;base64,…`；如果没有图片并带
   `imageError=wx_code_page_invalid`，说明小程序还没发布 `pages/scan/scan`。
1. 小程序登录（微信）→ 设备列表；
2. 点设备 → 小程序请求 `/auth/web/launch`，拿到 `https://nife-miniapp-web.yoobit.cn/launch?...`；
3. Caddy `/launch` → 账号服务签的令牌在 `client/web` 验证 → 发 2 小时 Cookie → `303 /mobile.html?...`；
4. `/mobile.html` 带 Cookie 返回 200，手机页连 `/ws`；
5. 同账号首次控制：账号服务会读取网页控制台的 `/controller-key` 并登记到账号，桌面被控端自动信任，通常不需要配对码；读取失败或网页控制台换身份时才回退到 6 位配对码。

也可以不用微信，用密码账号验证启动链路：

```bash
# 在 103 上（仅调试；不要打印 token/URL）
curl -s -X POST http://127.0.0.1:8080/auth/login \
  -H 'content-type: application/json' \
  -d '{"name":"niferemote","password":"niferemote"}'
# 用返回的 token 调 /auth/web/launch，再用 curl -L 打开返回的 URL
```

## 8. 排错

| 现象 | 检查 |
| --- | --- |
| `https://nife-miniapp-web.yoobit.cn/mobile.html` 打不开 | DNS、Caddy 证书、`docker ps`、`docker logs nife-miniapp-web` |
| 手机页显示“打开方式不对” | 是否从 `/launch` 进来；URL 里是否有 `session=` |
| 手机页一直“连接中” | 手机页容器的 `data/server-trust.txt` / relay 指纹；`docker logs nife-miniapp-web` |
| 电脑登录页显示“小程序码加载失败” | 看 `/auth/qr` 的 `imageError`；`wx_code_page_invalid` = 小程序还没发布 `pages/scan/scan`；`wx_credentials_invalid` = AppID/Secret 不对；`wx_code_unavailable` = 103 连不上微信 |
| 微信扫码没有打开小程序 | 小程序是否已发布；微信里是否是该小程序的开发者/体验成员；确认用的是微信“扫一扫”而不是普通相机 |
| 小程序提示“手机控制还没配置” | auth 的 `NIFE_REMOTE_AUTH_WEB_URL` 是否设置并重启 |
| 启动链接 401 | 两边 `NIFE_REMOTE_LAUNCH_SECRET` 是否完全一致、时钟、链接是否超过 120 秒 |
| 小程序打不开 web-view | 微信后台业务域名未配置，或 `MP_verify` 文件没放到 `/root/nife-web/verify` |
| 容器里没有 `mobile.html` | 构建镜像时没有 COPY `client/mobile.html`（见 Dockerfile） |
| 手机页显示“浏览器不支持” | 微信 WebView 不支持 WebCodecs；iOS 16.4+ / 较新 Android WebView |
