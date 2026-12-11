<p align="center"><img src="assets/icon.svg" width="96" alt="Nife Remote"></p>

<h1 align="center">Nife Remote</h1>

<p align="center"><b>High-performance, low-latency remote desktop</b><br>QUIC transport · hardware encoding and decoding · up to 120 fps<br>Windows client (host and controller) · browser console</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a></p>

---

Nife Remote is a **high-performance, low-latency** remote desktop: the screen is encoded on the GPU (AV1 / HEVC / H.264) at up to 120 fps and sent over QUIC; when the network slows down it skips to the latest frame instead of letting lag pile up; and the mouse pointer is drawn locally, so it moves without delay.

The same program is both the **host** (the device being controlled) and the **controller** (the device you control it from). The two sides meet through a **relay server** that you deploy yourself. It's small, and Docker Compose deploys it with one command. Enter the other side's 6-digit **control code** to connect.

> [!NOTE]
> **Work in progress (0.0.1).** Since protocol v9, client ⇄ server and host ⇄ controller each support a range of versions, new features are negotiated with capability bits and unknown messages are skipped, so later versions can be mixed; versions before v9 are incompatible, which is detected and reported (see [Protocol versions](docs/development.md#protocol-versions)).

## Performance

Every stage from capture to display is built for low latency:

- **Hardware encoding and decoding**: the host encodes on the GPU (NVENC / Quick Sync / AMF) in low-latency mode without B-frames; the controller decodes on the GPU (WebCodecs). Measured with a 4K screen streamed at 1080p, hardware AV1 encoding takes about 7 ms per frame (RTX graphics card)
- **The best format**: AV1 > HEVC > H.264, automatically picking the most efficient format both sides support; scaling and color conversion use SIMD, and all buffers are reused
- **No lag build-up**: the host limits the bytes in flight (≈ bitrate × (RTT + 50 ms)) and skips to the latest frame on a slow network; the bitrate follows the measured queueing delay and bandwidth on every acknowledgement, backing off within a few hundred milliseconds and recovering gradually
- **Direct path**: besides the relay, the two ends punch a direct path through their NATs (on the same LAN, or whenever the NAT isn't symmetric), so video and audio stop detouring through the server; the lower-latency path is picked automatically, and if the direct path breaks the session falls back to the relay without dropping
- **QUIC + BBR**: BBR congestion control is steadier than Cubic on lossy networks such as Wi-Fi or long-distance links; control messages, audio and video are queued separately, so mouse input and pings never wait behind a large frame; the relay only forwards bytes and never parses the video
- **Decode and show**: the decoder runs in low-latency mode, and each frame is drawn to a desynchronized canvas as soon as it's decoded, without waiting for vsync
- **Local pointer**: the remote cursor's shape is mirrored locally, and moving it happens locally
- **Low bandwidth**: no frames are sent while the screen is still, so an idle desktop uses almost nothing; sessions that aren't on screen drop to 5 fps

See [How it works → Video](docs/architecture.md#video) for details.

## Features

- **Windows system service**: the lock screen, the sign-in screen and UAC prompts can be seen and controlled, and the computer can be reached after boot, before anyone signs in
- **Fixed control codes**: they survive restarts, upgrades and even server restarts until you change them yourself
- **Console**: one window per computer, and the console only opens them and brings them forward. Computers you've connected to are saved and reconnect with one click; if one is offline, its window waits and connects as soon as it comes back
- **Web console**: the controller can also run in Docker and be used from a browser, with nothing to install on the computer you control from
- **Audio**: the host's system audio plays on the controller (Opus + adaptive jitter buffer), with optional A/V sync for watching videos. The other way, the controller's microphone can go into a virtual microphone on Windows hosts (Steam Streaming Microphone, there once Steam Remote Play has been used) for meetings and voice typing over there
- **Handy tools**: two-way clipboard sync, typing the clipboard as keystrokes, system shortcuts (Win, Alt+Tab, Ctrl+Shift+Esc…), multiple monitors, keyboard lock in fullscreen, quality presets
- **Secure by default**: sessions are end-to-end encrypted, so the relay server can't see the screen or keystrokes; the first connection needs the pairing code from the other computer's tray (it never goes through the server), and its identity is recognized afterwards; TLS 1.3 with certificate pinning, brute-force protection for control codes; the host always sees who is connected and can disconnect them with one click
- **Leaves nothing behind**: everything worth keeping is in one `config.toml`, other runtime files are deleted on exit, and nothing is left after [uninstalling](docs/usage.md#uninstalling)
- **English and Chinese**: follows the system language; notices from the other computer and the server also appear in **your** language

## Platforms

| Platform | Host | Controller | Notes |
|---|:-:|:-:|---|
| Windows 10 / 11 | ✅ | ✅ | Installed; the host runs as a system service |
| Browser (web console) | — | ✅ | Chrome / Edge, Safari 16.4+, Firefox 130+ |

**The client is Windows only.** The relay server (Docker) and the web console run on Linux. See [Known limitations](docs/limitations.md) for caveats.

## How it works

```mermaid
flowchart LR
    host["Host<br>Windows"]
    relay["Relay server<br>nife-remote-server (Docker)"]
    ctrl["Controller<br>desktop console / web console"]
    host <-->|"QUIC · UDP 4433"| relay
    relay <-->|"QUIC · UDP 4433"| ctrl
    host -. "direct (when possible)" .- ctrl
```

The host connects to the relay server and gets a 6-digit control code; the controller uses that code to find it. The server only registers codes, pairs sessions and forwards bytes; sessions are end-to-end encrypted, so it can't see their content. Both the host and the controller connect out to the server, so neither needs an open port or a public IP. Once a session starts, the two ends also try to punch a direct path; when that works, the video no longer goes through the server (otherwise it stays on the relay). See [How it works](docs/architecture.md) for details.

## Quick start

You need:

- A machine both sides can reach, with Docker and **UDP 4433** (relay) plus **TCP 443** (Caddy) open
- A Windows build machine, plus Rust, Node.js 20+ and CMake (see [Building](docs/building.md#requirements))

### 1. Deploy the server

One machine with Docker, **UDP 4433** (relay) and **TCP 443** (Caddy, account service) open.

**1) Fetch two files** (images only carry the program; ports, volumes and environment variables live in the compose file — no repository needed)

```bash
mkdir -p ~/nife-remote && cd ~/nife-remote
base=https://raw.githubusercontent.com/OliverMao/nife-remote/main   # jsDelivr mirror: https://cdn.jsdelivr.net/gh/OliverMao/nife-remote@main
curl -fsSLO $base/docker-compose.yml
curl -fsSL  $base/.env.example -o .env
```

**2) Fill in `.env`**

```ini
NIFE_REMOTE_IMAGE=mirror.naig.us/nife-remote-server:0.0.1
NIFE_REMOTE_AUTH_IMAGE=mirror.naig.us/nife-remote-auth:0.0.3
NIFE_REMOTE_AUTH_RELAY_HOST=relay.example.com:4433   # relay clients connect to (passed through as-is)
NIFE_REMOTE_AUTH_RELAY_FP=                           # empty = clients accept the relay certificate
```

**3) Caddy proxies the account service** (clients and the web console use `https://auth.example.com`)

```caddyfile
auth.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

Put it in `/etc/caddy/Caddyfile` next to your other sites, then `systemctl reload caddy`. The domain must resolve
to this machine and `80` / `443` must be open; Caddy obtains the certificate.

**4) Start**

```bash
docker compose pull && docker compose up -d
curl -s https://auth.example.com/health        # {"ok":true,...,"relay":"relay.example.com:4433"}
curl -s https://auth.example.com/relay         # {"relay":{"address":"...","fingerprint":""}}
```

An account `niferemote` / `niferemote` is created on first start — change the password after signing in.
Accounts are optional: the desktop shows a WeChat mini program code, WeChat opens the mini program and confirms it, and the
resulting account is keyed by the WeChat openid (devices then bind to that identity). AppID / AppSecret are
mock placeholders by default — see the "微信小程序码登录" section of `server/auth/README.md`.

- The relay **must not** go through Caddy: it is QUIC on UDP 4433, clients connect to it directly
- Data lives in `data/` (certificate, control-code database, `auth/accounts.json`) — **keep it**
- Upgrade: change the tag in `.env` → `docker compose pull && docker compose up -d`
- The account service may run on a different machine than the relay: it only hands out the address and fingerprint

### 2. Build the client (Windows)

```powershell
cd client
npm install
npm run tauri build            # installer: bundle/nsis/Nife Remote_<version>_x64-setup.exe
```

Which account service the client talks to is decided **at build time only** — neither the UI nor the config file can
change it, and the UI never shows it. At build time it comes from `NIFE_REMOTE_AUTH`, then `client/.env`, then the
official default `https://nife-remote-auth.naig.us`, so `npm run tauri build` works as is; set the variable (or
`client/.env`) to use your own. The relay address and fingerprint are handed out by the account service.

### 3. Connect

1. Install Nife Remote on both computers (run the installer, which needs administrator rights)
2. On the computer **to be controlled**, right-click the tray icon to see its 6-digit **control code** (the console's home page shows it too)
3. On **your** computer open Nife Remote (the console opens at startup; if you closed it, choose **Open console** in the tray menu) and enter the code. The first time you connect to that computer, also enter the 6-digit **pairing code** from its tray menu; after that it isn't needed

The full guide is in [Usage](docs/usage.md).

### Without installing a client: the web console

Start the web console on any machine with Docker and use it from a browser:

```bash
mkdir -p client/web && cd client/web
base=https://raw.githubusercontent.com/OliverMao/nife-remote/main
curl -fsSLO $base/client/web/docker-compose.yml
curl -fsSL  $base/client/web/.env.example -o .env
```

Three values in `.env`:

```ini
NIFE_REMOTE_WEB_PORT=3000                            # 8080 is taken by the account service
NIFE_REMOTE_SERVER=relay.example.com:4433            # relay address
NIFE_REMOTE_SERVER_FP=<relay certificate fingerprint>
```

```bash
docker compose pull && docker compose up -d
```

Open `http://localhost:3000` on that machine, or `https://<its address>:3000` from other computers (self-signed
certificate, accept the warning). For a real certificate add `web.example.com { reverse_proxy 127.0.0.1:3000 }` to
the Caddyfile; access password: `NIFE_REMOTE_WEB_PASSWORD=...`.

## Documentation

| Document | Contents |
|---|---|
| [Usage](docs/usage.md) | Host, Windows installation, configuration file, uninstalling, console, quality, language |
| [Building](docs/building.md) | Windows requirements and packages, signing, APK |
| [How it works](docs/architecture.md) | Architecture, source layout, Windows service, video and audio pipelines, A/V sync, files on disk |
| [Security](docs/security.md) | Encryption and pinning, brute-force protection, control codes and resume tokens |
| [Known limitations](docs/limitations.md) | Known issues |
| [Development](docs/development.md) | Tests, debugging tools, project conventions |

## Security notes

- Everything runs over TLS 1.3 (QUIC), and clients verify the server by its certificate fingerprint. A client built without a fingerprint remembers the server's certificate on its first connection and refuses a different one later, so only that first connection is unprotected; pin the fingerprint for releases
- **End-to-end encryption**: the picture, sound, keyboard and mouse input and the clipboard are encrypted between the host and the controller, so the relay server can neither read nor alter them; it only knows who connected to whom, when, and how much traffic flowed. The web console is where end-to-end encryption ends, so the machine running it can see the picture
- **Control code + pairing code**: the server knows every control code, so the first connection also needs the pairing code from the host's tray (it never goes through the server, and pairing pauses after 5 wrong codes); the host then remembers that controller. The Windows host runs as SYSTEM, so whoever can connect controls the computer with administrator rights; the host's tray always shows who is connected and lets you disconnect them or change the control code or pairing code

See [Security](docs/security.md) for details.

## Contributing

| Directory | Contents |
|---|---|
| `crates/` | The protocol (`nife-remote-proto`) and the client-to-relay link (`nife-remote-link`) |
| `server/core/` | Relay server (Rust + QUIC) |
| `server/auth/` | Account service (Python + FastAPI: accounts, WeChat mini program code sign-in and their devices) |
| `miniapp/` | WeChat mini program: mini program code sign-in, device list, and mobile control (opens the web console in a web-view) |
| `client/web/` | Web console (same UI and console protocol as the desktop app, just a different shell: runs in a browser) |
| `client/` | Desktop client: Tauri (Rust) + React UI, which the web console uses too |

How to run the tests, the debugging tools and the project conventions (protocol versions, UI strings…) are in [Development](docs/development.md).

## License

[MIT](LICENSE)
