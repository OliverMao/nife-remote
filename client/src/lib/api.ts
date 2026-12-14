// 与 Rust 端的命令 / 数据结构一一对应。
//
// 控制台有两种运行方式，界面完全相同（见 Backend）。会话都走同一种 WebSocket（console.ts，协议见
// crates/nife-remote-link/src/console.rs），只是连的地方不同：
// * 桌面版：Tauri 窗口，连本程序只监听 127.0.0.1 的服务；窗口、我的设备这些走 invoke（backend/tauri.ts）；
// * 网页版：浏览器打开 nife-remote-web（client/web/）的端口，连它的 `/ws`（backend/web.ts）。
//
// 对会话的操作是 Command（与 Rust 的 nife_remote_link::controller::Command 相同，Android 也一样），
// 画面 / 光标 / 声音是媒体包（见 media.ts）。样例见 crates/nife-remote-link/tests/protocol.json。
//
// 和 Rust 之间的 JSON 全都是 camelCase：字段名、枚举值（"h264"、"android"、"quickSettings"），
// 带字段的联合类型用一个字段标明是哪一种（命令 cmd、事件和输入 type、问题和提示 kind）。
import { isTauri } from "@tauri-apps/api/core";
import { tauriBackend } from "./backend/tauri";
import { webBackend } from "./backend/web";
import type { MediaView, ViewOutput } from "./console";
import type { Lang } from "./i18n";
import type { SessionTarget } from "./session-window";

export type Codec = "h264" | "h265" | "av1";

/**
 * 被控端缩放画面时优先什么（nife_remote_proto::session::VideoPriority）：
 * latency：在显卡上缩放，画面不经过 CPU；clarity：在 CPU 上用更锐利的算法缩放。不需要缩放时一样
 */
export type VideoPriority = "latency" | "clarity";

/** 与 nife_remote_proto::session::QualitySettings 对应 */
export interface QualitySettings {
  fps: number;
  bitrateKbps: number;
  /** 输出画面短边上限，0 = 原始分辨率 */
  maxShort: number;
  adaptive: boolean;
  codec: Codec;
  /** 不带（之前保存的画质、Android）就是 latency */
  priority?: VideoPriority;
}

export interface DisplayInfo {
  index: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
}

export type ServerState =
  | { state: "connecting" }
  | { state: "connected" }
  | { state: "disconnected"; reason: Problem };

/**
 * 显示给用户的问题，与 Rust 端 nife_remote_link::Problem 一一对应（JSON 以 kind 区分）。
 *
 * Rust 端只传类型，界面显示时才按当前语言变成文字（见 messages.ts 的 problemText），
 * 所以不会出现别的电脑或服务器的语言，切换语言时已显示的问题也会跟着变。
 * `detail` 是技术信息（英文），原样显示。
 */
export type Problem =
  // 与中转服务器的连接
  | { kind: "serverUnreachable"; detail: string }
  | { kind: "certMismatch" }
  | { kind: "incompatible"; server: number; client: number }
  | { kind: "serverLost"; detail: string }
  /** 还没填中转服务器地址：不连接也不重试，见 client/src-tauri 的 config::server_configured */
  | { kind: "noServer" }
  // 连接被控端
  | { kind: "notConnected" }
  | { kind: "invalidCode" }
  | { kind: "codeNotFound" }
  | { kind: "rateLimited" }
  | { kind: "hostBusy" }
  | { kind: "serverTimeout" }
  /** 重连时对方不在线（服务器确认过是之前连上的那台）：对方重新上线时会收到 onHostOnline */
  | { kind: "hostOffline" }
  // 端到端加密（见 Rust 的 nife_remote_proto::handshake）
  /** 对方的身份（公钥）和记下的不一样：不自动重连，用户确认是对方重装之后输入配对码重新配对 */
  | { kind: "hostKeyChanged" }
  /** 对方要求配对码（第一次连这台电脑） */
  | { kind: "pairingRequired" }
  | { kind: "pairingFailed" }
  /** 对方暂停了配对（有人多次输错配对码） */
  | { kind: "pairingUnavailable" }
  /** 与对方的会话版本不兼容：peer 比 ours 大要更新本机，否则对方更新 */
  | { kind: "peerIncompatible"; peer: number; ours: number }
  // 会话
  | { kind: "hostEnded" }
  | { kind: "hostUnresponsive" }
  | { kind: "kicked" }
  | { kind: "codeChanged" }
  /** 被控端的用户拒绝了连接 */
  | { kind: "declined" }
  /** 被控端的用户一直没有回应连接请求 */
  | { kind: "unanswered" }
  | { kind: "sessionEnded" }
  // 其它
  | { kind: "noSession" }
  | { kind: "noClipboardText" }
  /** 账号服务回的错误：`code` 是服务端的错误码，界面按它显示本地化的说法 */
  | { kind: "account"; code: string }
  | { kind: "failed"; detail: string }
  // 只在控制台里产生（Rust 端没有）
  /** 与控制端服务（桌面版：本程序；网页版：nife-remote-web）的连接断了 */
  | { kind: "consoleLost" }
  /** 浏览器不允许读取剪贴板 */
  | { kind: "clipboardBlocked" };

/** 被控端发来的提示，与 Rust 端 nife_remote_link::controller::NoticeView 对应 */
export type RemoteNotice =
  | { kind: "noDisplays" }
  | { kind: "wayland" }
  | { kind: "captureFailed"; detail: string }
  /** 屏幕采集恢复：撤下 captureFailed（本身不显示） */
  | { kind: "captureRecovered" }
  /** 被控端无法采集声音（只发给开着声音的控制端） */
  | { kind: "audioFailed"; detail: string }
  /** 声音采集恢复：撤下 audioFailed（本身不显示） */
  | { kind: "audioRecovered" }
  /** 被控端缺少的系统权限（Windows 上恒为 false，保留字段兼容协议） */
  | { kind: "missingPermissions"; screen: boolean; input: boolean };

export interface AppInfo {
  version: string;
  /** 这个版本能不能登录（账号服务地址在打包时写死，界面不显示也改不了） */
  accountReady: boolean;
  /** 中转服务器地址（由账号服务分配，界面上只显示） */
  server: string;
  /** 配置过中转服务器没有：false 时 `server` 只是占位的 127.0.0.1:4433，不连接也不重试 */
  configured: boolean;
  /** 被控端看到的本控制端名称（桌面版是计算机名） */
  hostname: string;
  lang: Lang;
  /** 配置文件（也保存着"我的设备"）的路径；网页版没有 */
  configPath?: string | null;
}

/** 账号（在中转服务器旁边的账号服务里，见 server/auth；与 Rust 端 accounts::AccountInfo 对应）：不含密码 */
/** 账号里的一台设备（Rust 端 accounts::AccountDevice）：登录同一个账号的设备 */
export interface AccountDevice {
  /** 6 位控制码 */
  code: string;
  /** 那台设备的控制台端到端公钥（64 位十六进制）：同账号的设备互相认，不用输配对码 */
  key: string;
  /** 这台设备现在在线（设备连上账号服务就是在线，见 server/auth 的 /auth/ws） */
  online: boolean;
  /** 设备名（服务端记着的，来自那台设备的报到） */
  name: string;
  /** 系统（同上） */
  os: string;
}

export interface AccountInfo {
  id: string;
  name: string;
  /** 注册时间（Unix 秒） */
  createdAt: number;
  /** 登录同一个账号的设备（控制码）：左栏"我的设备"显示的就是它 */
  devices: string[];
  /** 这些设备的控制台公钥（控制码 → 公钥），用来免配对 */
  deviceKeys: Record<string, string>;
  /** 这些设备现在在不在线（控制码 → 在线；账号服务维护） */
  deviceOnline: Record<string, boolean>;
  /** 这些设备的说明（控制码 → 名字、系统）：本机没连过的设备也能显示名字 */
  deviceInfo: Record<string, { name: string; os: string }>;
  /** 微信扫码创建 / 登录的账号（老版本服务端不返回，按 false） */
  wechat?: boolean;
  /** 有没有密码；微信账号刚开始没有，可以之后再设（老版本服务端不返回，按 true） */
  hasPassword?: boolean;
  /** 微信昵称（只用于显示；服务端没有就是 null） */
  nickname?: string | null;
  /** 账号登记的额外受信控制端公钥（网页控制台 / 手机页） */
  controllers?: string[];
}

/** 扫码登录的票据（Rust 端 accounts::QrTicket）：服务端直接返回微信小程序码 */
export interface QrTicket {
  ticket: string;
  /** 旧版二维码内容；新客户端不画它，只做兼容 */
  content: string;
  /** 微信小程序码：`data:image/png;base64,…`；生成失败时为空 */
  image: string;
  /** 小程序码生成失败的原因（`wx_code_page_invalid` 等） */
  imageError?: string | null;
  /** 服务端是否处于微信 mock 模式 */
  mock?: boolean;
  /** 过期时刻（Unix 秒） */
  expiresAt: number;
  /** 还剩几秒 */
  ttl: number;
}

export type QrState = "pending" | "scanned" | "confirmed" | "canceled" | "expired";

/** 扫码票据的轮询结果（Rust 端 accounts::QrPoll） */
export interface QrPoll {
  state: QrState;
  expiresAt: number;
  ttl: number;
  /** confirmed 时是登录后的账号（凭证此时已经存进本机 session.json） */
  account?: AccountInfo | null;
}

/** 界面自己的偏好和记录（profile.json，与 Rust 端 profile::Profile 对应） */
export interface Profile {
  /** 允许他人远程协助（关掉之后正在控的全部断开，也不再接受新的） */
  allowAssist: boolean;
  /** 验证方式：配对码 / 本机同意 / 不用验证 */
  verify: "pairing" | "approval" | "open";
  /** 收藏的设备ID */
  favorites: string[];
  /** 最近连接（新的在前） */
  recent: ProfileRecent[];
}

export interface ProfileRecent {
  code: string;
  name: string;
  /** 最后一次连接的时间（Unix 秒） */
  at: number;
}

/** 本机连接码等被控端状态（与 Rust 端 status::HostStatus 对应）：首页显示自己现在能不能被连 */
export interface HostStatus {
  /** 被控端与服务器的连接 */
  server: ServerState;  /** 本机的控制码，连上服务器之后才有 */
  code: number | null;
  /** 正在控制本机的控制端 */
  controllers: HostController[];
  /** 配对码（第一次连接本机时要输入）；null = 不要配对码 */
  pairing: string | null;
  /** 有人多次输错配对码，配对暂停了 */
  pairingLocked: boolean;
  /** 配对过的控制端数 */
  paired: number;
}

export interface HostController {
  sessionId: number;
  peer: { name: string; ip: string };
  /** 端到端握手之后的安全码（两边显示的一样） */
  safety?: string | null;
}

/** "我的设备"里的一台：连接过的电脑（与 Rust 端 devices::Device 对应，保存在 config.toml 的 [[device]] 里） */
export interface SavedDevice {
  /** 6 位控制码 */
  code: string;
  /** 用户起的名字，null 表示用对方的设备名 */
  alias: string | null;
  /** 对方的设备名 */
  name: string;
  os: string;
  /** 重连凭证：对方不在线时等它上线，不算猜码 */
  resume: ResumeToken | null;
  /** 最后一次连上的时间（Unix 毫秒） */
  lastUsed: number;
  /** 上次用的画质 */
  quality: QualitySettings | null;
  /** 对方的端到端加密公钥（64 位十六进制，第一次连上时记下）：之后只认它 */
  hostKey: string | null;
}

/** 窗口里会话的状态（与 lib/session.ts 的 SessionState 相同，这里不 import 它以免循环） */
export type OpenSessionState = "connecting" | "approving" | "live" | "reconnecting" | "waiting" | "closed";

/** 开着的远程窗口（控制台左栏"会话中"）：一台电脑一个窗口，显示器可以拖出来单独成窗口 */
export interface OpenSession {
  code: string;
  /** 这个窗口固定看的显示器（被控端的显示器序号）；null = 由被控端决定 */
  display: number | null;
  /** 对方的设备名；还没连上时是空串 */
  name: string;
  state: OpenSessionState;
}

/**
 * 重连凭证（与 nife_remote_proto::signal::ResumeToken 对应，16 个字节）：连上时得到，会话断了之后重连时原样带上。
 * 带凭证的重连不会被服务器当成猜控制码而限速；对方不在线时回答 hostOffline，对方回来时通知 onHostOnline
 */
export type ResumeToken = number[];

export interface SessionInfo {
  sid: number;
  code: string;
  hostName: string;
  hostOs: string;
  resume: ResumeToken;
  /** 对方的端到端加密公钥：记进我的设备，下次连时带上（ConnectOptions.hostKey） */
  hostKey: string;
  /** 安全码：对方托盘里显示的是同一个 */
  safety: string;
  /** 双方都支持、界面用得上的会话能力：目前只有 `"mic"`（见 nife_remote_proto::features::session） */
  features: string[];
}

/**
 * 怎样连这台电脑（除了控制码），开始时的画质和声音。与 Rust 的 nife_remote_link::controller::ConnectOptions 对应，
 * 三种界面的 connect 都是这些字段加上控制码
 */
export interface ConnectOptions {
  /** 重连凭证：之前连上时得到的，第一次连接时为 null */
  resume: ResumeToken | null;
  /** 之前记下的对方公钥：只认它（对不上是 hostKeyChanged） */
  hostKey: string | null;
  /** 配对码（对方要求配对时） */
  pairing: string | null;
  /** 开始时的画质：在端到端握手里交给对方，它一开始就按这个建编码器 */
  settings: QualitySettings;
  /** 开始时要不要声音（同上） */
  audio: boolean;
  /** 本机能解码的格式（降序）：被控端据此在"双方都支持"的格式里挑、降级，例如 AV1 建不起来时退 H.265 而不是直接退 H.264 */
  codecs: Codec[];
}

/** 被控端的平台，与 nife_remote_proto::session::Platform 对应（对方的版本更新、报了这边不认识的平台时是 linux） */
export type Platform = "windows" | "mac" | "linux" | "android";

/**
 * 被控端能不能接本机的麦克风（nife_remote_proto::session::MicState）：unsupported = 那个平台还不支持；
 * noDevice = 没有虚拟麦克风（Windows：Steam Streaming Microphone）；busy = 别的控制端在用；failed = 打不开、在重试
 */
export type MicState = "unsupported" | "noDevice" | "ready" | "busy" | "failed";

/** 系统操作（手机的导航键等），与 nife_remote_proto::session::SystemAction 对应 */
export type SystemAction =
  | "back"
  | "home"
  | "recents"
  | "notifications"
  | "quickSettings"
  | "screenshot"
  | "lockScreen"
  | "powerMenu"
  | "volumeUp"
  | "volumeDown";

export type SessionEvent =
  | {
      type: "hello";
      hostname: string;
      os: string;
      version: string;
      displays: DisplayInfo[];
      current: number;
      codecs: Codec[];
      platform: Platform;
      /** 能接收多点触摸（控制台用鼠标，不发触摸） */
      touch: boolean;
      /** 支持的系统操作 */
      actions: SystemAction[];
    }
  /** 被控端在等它的用户同意这次连接，同意之后才会收到 hello */
  | { type: "awaitingApproval" }
  | { type: "displays"; displays: DisplayInfo[]; current: number }
  | {
      type: "stats";
      fps: number;
      kbps: number;
      rttMs: number | null;
      width: number;
      height: number;
      frames: number;
      /** 画面是从直连来的（两台设备之间打通的路，不经过服务器） */
      direct: boolean;
    }
  | { type: "encoder"; codec: Codec; name: string; hardware: boolean; width: number; height: number }
  | { type: "notice"; notice: RemoteNotice }
  /** 被控端复制的文本（只有网页版会收到，由 backend/web.ts 处理） */
  | { type: "clipboard"; text: string }
  /** 被控端能不能接本机的麦克风：会话开始时一次，之后有变化再来；对方的版本旧时没有。detail：出错时的技术信息 */
  | { type: "mic"; state: MicState; detail: string | null }
  // ── 文件传输（见 lib/files.ts），`req` / `id` 对回命令里的 ──
  | { type: "closed"; reason: Problem; retry: boolean };

/**
 * 文件传输：对面发来的一条消息（`fs-peer` 事件，见 src-tauri/src/peer.rs）
 *
 * `gone` 有值 = 隧道断了（对方关窗口、掉线），`data` 有值是这条回答。
 */
export interface FsPeerMessage {
  tid: number;
  data?: { req?: number; ok?: unknown; err?: string };
  gone?: string;
}

/**
 * 端口转发的一条规则（与 `client/src-tauri/src/ports.rs` 的 `RuleInfo` 对应）
 *
 * 一条规则 = 本机 `127.0.0.1:local` ↔ 对方电脑的 `127.0.0.1:remote`。
 * `state`：`idle`（没在转）/ `starting`（正在连对方）/ `listening` / `failed`（`error` 里有原因）。
 */
export interface PortRule {
  id: number;
  code: string;
  name: string;
  remote: number;
  local: number;
  state: "idle" | "starting" | "listening" | "failed";
  error: string;
  conns: number;
  sent: number;
  received: number;
}

/**
 * 文件传输窗口里能直接跳过去的位置（与 `client/src-tauri/src/host/files.rs` 的 `FsPlace` 对应）
 *
 * `kind`：`drive` / `desktop` / `documents` / `downloads` / `pictures` / `videos` / `music`
 * （界面按它挑图标和名字，`name` 只有盘有卷标时才有值）。
 */
export interface FsPlace {
  name: string;
  path: string;
  kind: string;
}

/** 文件传输里的一个目录项（与 Rust 的 `nife_remote_proto::session::FsEntry` 对应） */
export interface FsEntry {
  name: string;
  dir: boolean;
  size: number;
  /** 修改时间（Unix 秒；0 = 不知道） */
  modified: number;
}

export type MouseButton = "left" | "right" | "middle" | "back" | "forward";

export type TouchPhase = "down" | "move" | "up" | "cancel";

/** 与 nife_remote_proto::session::InputEvent 对应（以 type 区分） */
export type InputEvent =
  /** 移到这个位置（0..1，相对当前显示器的画面） */
  | { type: "mouseMove"; x: number; y: number }
  /** 相对移动（被控端光标隐藏时，例如游戏里转视角）：鼠标的原始计数，约等于被控端的像素 */
  | { type: "mouseDelta"; dx: number; dy: number }
  | { type: "mouseButton"; button: MouseButton; down: boolean }
  | { type: "wheel"; dx: number; dy: number }
  | { type: "key"; code: string; down: boolean }
  | { type: "text"; text: string }
  /** 触摸点（只发给能接收触摸的被控端；控制台用鼠标，不发） */
  | { type: "touch"; id: number; phase: TouchPhase; x: number; y: number }
  | { type: "system"; action: SystemAction }
  | { type: "releaseAll" };

/** 对会话的操作，与 nife_remote_link::controller::Command 对应（JSON 以 cmd 区分） */
export type Command =
  | { cmd: "input"; sid: number; events: InputEvent[] }
  | { cmd: "settings"; sid: number; settings: QualitySettings }
  /** 请被控端马上编一个关键帧 */
  | { cmd: "keyframe"; sid: number }
  /** 切换到被控端的另一个显示器 */
  | { cmd: "display"; sid: number; index: number }
  /** 开启 / 关闭被控端的声音 */
  | { cmd: "audio"; sid: number; enabled: boolean }
  /** 打开 / 关闭本机的麦克风（打开之后 Worker 把编好的声音包发给控制端服务，见 media.ts 的 micMessage） */
  | { cmd: "mic"; sid: number; enabled: boolean }
  /** 把这里复制的文本发给被控端（网页版：浏览器自己读剪贴板） */
  | { cmd: "clipboard"; sid: number; text: string }
  /** 打开 / 关闭剪贴板同步 */
  | { cmd: "clipboardSync"; sid: number; enabled: boolean }
  /** 收到了第 seq 帧画面（累积确认；控制台的 Worker 收到画面时自己发，走二进制，见 ack.ts） */
  | { cmd: "ack"; sid: number; seq: number }
  /** 文件传输：要被控端的盘符和默认目录（`req` 在回答里对回来） */
  | { cmd: "disconnect"; sid: number };

/** 控制台与控制端服务之间的通道。会话的部分两种运行方式共用（console.ts 的 ConsoleLink） */
export interface Backend {
  /** desktop = 桌面版（Tauri 窗口）；web = 网页版（浏览器） */
  readonly kind: "desktop" | "web";
  appInfo(): Promise<AppInfo>;
  serverStatus(): Promise<ServerState>;
  /** 返回取消订阅的函数 */
  onServerStatus(cb: (s: ServerState) => void): () => void;
  /** 本机连接码等（只有桌面版；网页版没有被控端，返回 null） */
  hostStatus(): Promise<HostStatus | null>;
  /** 本机连接码变了（连上服务器、换了码、有人连上来）。返回取消订阅的函数 */
  onHostStatus(cb: (s: HostStatus) => void): () => void;
  /** 会话的画面：canvas 交给 Worker 绘制（之后主线程不能再画它），`out` 收它的消息 */
  view(canvas: HTMLCanvasElement, out: ViewOutput): MediaView;
  /**
   * 在一台电脑**自己的窗口**里打开远程画面（已经开着就切过去）。会话在那个窗口里建立，
   * 管理界面只负责打开（见 components/SessionWindow.tsx）：桌面版是新窗口，网页版是新标签页
   */
  openSessionWindow(target: SessionTarget): Promise<void>;
  /** 开着的远程窗口（桌面版才有；网页版是浏览器的标签页，控制台不知道） */
  sessionWindows(): Promise<OpenSession[] | null>;
  /** 开着的远程窗口变了（打开了、关掉了、里面的会话状态变了）。返回取消订阅的函数 */
  onSessionWindows(cb: (list: OpenSession[]) => void): () => void;
  /** 切到已经开着的远程窗口（桌面版；`display` 是固定看某个显示器的那一个） */
  focusSession(code: string, display: number | null): Promise<void>;
  /** 远程窗口报告自己的名字和状态：控制台左栏"会话中"显示它（桌面版） */
  reportSession(code: string, display: number | null, name: string, state: OpenSessionState): Promise<void>;
  /**
   * 连接。`opts`：重连凭证、记下的对方公钥、配对码、开始时的画质和声音（见 ConnectOptions）；
   * `view`：画面和声音交给它；`onEvent`：会话事件；`clipboard`：开始时是否同步剪贴板
   */
  connect(
    code: string,
    opts: ConnectOptions,
    view: MediaView,
    onEvent: (ev: SessionEvent) => void,
    clipboard: boolean,
  ): Promise<SessionInfo>;
  /**
   * 这些设备现在能不能连（"我的设备"用）：每一项是控制码和以前连上它时得到的重连凭证。
   * 返回现在在线的控制码；服务器不懂这个功能（旧版本）时返回 null，界面就不显示在线状态
   */
  presence(devices: { code: string; resume: ResumeToken }[]): Promise<string[] | null>;
  /** 在等的被控端（connect 返回过 hostOffline）重新上线了，参数是控制码（数字）。返回取消订阅的函数 */
  onHostOnline(cb: (code: number) => void): () => void;
  /** 对会话的操作（画面的确认由 Worker 在收到画面时自己发） */
  command(c: Command): Promise<void>;
  /** 清理本地缓存（临时文件 + 界面偏好），返回删掉的字节数。设备、控制码、登录状态不动 */
  clearCache(): Promise<number>;
  /** 重新问一次中转服务器（连接失败时自动调用；"重试"按钮也先调这个）；分配变了返回 true */
  relayRefresh(): Promise<boolean>;
  /** 分配没变时也立即重连一次中转服务器（不等退避；"重试"按钮用，只有桌面版） */
  controllerRetry(): Promise<void>;
  /** 重启程序，让新的服务器设置生效（只有桌面版） */
  restartApp(): Promise<void>; 
  /** 改本机的配对码（6 位数字，本机生成的；马上生效，写进 config.toml）。只有桌面版 */
  savePairing(code: string): Promise<void>;
  /** 断开所有正在控制本机的控制端 */
  kickAll(): Promise<void>;
  /** 断开某一路控制端 */
  kickSession(sessionId: number): Promise<void>;
  /** 现在登录的本机账号（没登录是 null） */
  accountGet(): Promise<AccountInfo | null>;
  /** 打开界面时刷新登录状态（凭证过期就变成没登录） */
  accountRefresh(): Promise<AccountInfo | null>;
  /** 账号服务的地址（显示 / 排查用） */
  /** 注册一个账号（注册完直接登录） */
  accountRegister(name: string, password: string): Promise<AccountInfo>;
  accountLogin(name: string, password: string): Promise<AccountInfo>;
  /** 申请一张扫码登录票据（服务端生成微信小程序码，图片在 image 里） */
  accountQrCreate(): Promise<QrTicket>;
  /** 轮询扫码状态；confirmed 时凭证已经存进本机，account 是登录后的账号 */
  accountQrPoll(ticket: string): Promise<QrPoll>;
  /** 取消这次扫码登录（关掉登录页 / 过期时调用，失败不要紧） */
  accountQrCancel(ticket: string): Promise<void>;
  /** 改密码（成功后服务端作废旧凭证，本机换成新的） */
  accountChangePassword(oldPassword: string, newPassword: string): Promise<AccountInfo>;
  /** 账号新增受信控制端（网页控制台 / 手机页）时推送公钥 */
  onAccountControllers(cb: (controllers: string[]) => void): () => void;
  /** 登录同一个账号的设备（控制码 + 各自的控制台公钥、名字、系统） */
  accountDevices(): Promise<AccountDevice[]>;
  /** 登记一台设备（只动这一台，返回登记后的完整列表） */
  accountAddDevice(code: string, key: string): Promise<AccountDevice[]>;
  /** 把一台设备移出账号（只动这一台，返回移除后的完整列表） */
  accountRemoveDevice(code: string): Promise<AccountDevice[]>;
  /** 报个到（每 30 秒一次）：账号里的其它设备据此看到本机在线 */
  accountHeartbeat(code: string): Promise<void>;

  /** 打开一台电脑的**文件传输**窗口（一个控制码一个窗口；已经有了就切到前面） */
  openFilesWindow(target: { code: string; name: string }): Promise<void>;
  /** 和同账号的另一台设备（控制码）开一条文件传输隧道，返回隧道号 */
  peerFsOpen(code: string): Promise<number>;
  /** 往隧道里发一条请求（`data` 原样交给对面） */
  peerFsSend(tid: number, data: Record<string, unknown>): Promise<void>;
  /** 关掉隧道 */
  peerFsClose(tid: number): void;
  /** 对面发来的回答 / 隧道断了。返回取消订阅的函数 */
  onFsPeer(cb: (m: FsPeerMessage) => void): () => void;

  /** 打开一台电脑的**端口转发**窗口（一个控制码一个窗口；已经有了就切到前面） */
  openPortsWindow(target: { code: string; name: string }): Promise<void>;
  /** 现在这几条端口转发规则 */
  portsList(): Promise<PortRule[]>;
  /** 加一条并开始转发（`local` 填 0 = 由系统挑一个空闲端口） */
  portsAdd(target: { code: string; name: string; remote: number; local: number }): Promise<PortRule>;
  portsStart(id: number): Promise<void>;
  portsStop(id: number): Promise<void>;
  portsRemove(id: number): Promise<void>;
  /** 规则变了（状态、连接数、流量）。返回取消订阅的函数 */
  onPortsChanged(cb: (list: PortRule[]) => void): () => void;

  /** 账号的设备列表变了（账号服务推的：名字、系统、在线状态，见 src-tauri/src/presence.rs） */
  onAccountDevices(cb: (devices: AccountDevice[]) => void): () => void;

  // ── 本地文件（文件传输窗口左边那一栏；网页版不能用） ──
  /** 本机的盘符和默认目录 */
  localRoots(): Promise<{ places: FsPlace[]; home: string }>;
  localList(path: string): Promise<{ path: string; parent: string | null; entries: FsEntry[] }>;
  /** 本机的这个文件存不存在 */
  localExists(path: string): Promise<boolean>;
  /** 打开本机的一个文件：`write` 为真时清空重写；返回要读的文件大小 */
  localOpen(id: number, path: string, write: boolean): Promise<number>;
  /** 读一块（`data` 是 base64） */
  localRead(id: number, offset: number, len: number): Promise<{ data: string; eof: boolean }>;
  localWrite(id: number, offset: number, data: string): Promise<void>;
  localClose(id: number): Promise<void>;
  /** 本机的控制台公钥（64 位十六进制）；网页版返回空 */
  controllerPublicKey(): Promise<string>;
  /** 登录同一个账号的其它设备的控制台公钥：它们连本机不用输配对码 */
  trustControllers(keys: string[]): Promise<void>;
  accountLogout(): Promise<void>;
  /** 界面自己的偏好和记录 */
  profileGet(): Promise<Profile>;
  /** 允许他人远程协助 */
  profileSetAllow(allow: boolean): Promise<Profile>;
  /** 验证方式 */
  profileSetVerify(verify: "pairing" | "approval" | "open"): Promise<Profile>;
  /** 收藏 / 取消收藏一台设备 */
  favoriteToggle(code: string): Promise<Profile>;
  /** 记一条最近连接 */
  recentPush(code: string, name: string): Promise<Profile>;
  /** 最近连接：删一条（给 code）或全部清掉（不给） */
  recentDrop(code?: string): Promise<Profile>;

  /** 读取本机剪贴板文本（用于"作为按键输入"） */
  localClipboardText(): Promise<string>;
  /** 切换界面语言（桌面版同时作用于托盘菜单） */
  setLanguage(lang: Lang): Promise<void>;
  /** 语言被切换（包括在托盘菜单里切换） */
  onLangChanged(cb: (lang: Lang) => void): () => void;
  /** 让窗口全屏（桌面版；网页版只有网页全屏，什么也不做） */
  setWindowFullscreen(on: boolean): Promise<void>;
  /** 窗口退出了全屏（例如按了系统快捷键） */
  onWindowFullscreenExit(cb: () => void): () => void;
  /** 我的设备（桌面版：config.toml 里的）。返回 null 表示不能保存（网页版：只在本页面的内存里） */
  loadDevices(): Promise<SavedDevice[] | null>;
  /** 保存整个列表 */
  saveDevices(devices: SavedDevice[]): Promise<void>;
  /** 桌面版的无边框窗口（标题栏和窗口按钮由界面自己画）；网页版在浏览器里，为 null */
  readonly frame: WindowFrame | null;
}

/** 无边框窗口的操作。拖动和双击最大化由 Tauri 按 data-tauri-drag-region 处理 */
export interface WindowFrame {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  isMaximized(): Promise<boolean>;
  /** 窗口大小变化（包括最大化 / 还原）。返回取消订阅的函数 */
  onResized(cb: () => void): () => void;
  /** 请求关闭：和点系统的关闭按钮、Alt+F4 一样，先经过 onCloseRequested */
  close(): Promise<void>;
  /** 直接关闭窗口 */
  destroy(): Promise<void>;
  /** 把窗口藏起来（托盘里还在，点"打开控制台"再出来） */
  hide(): Promise<void>;
  /** 改窗口标题（无边框窗口只在任务栏里看得到；远程窗口用它显示对方的设备名） */
  setTitle(title: string): Promise<void>;
  /** 用户要关闭窗口：回调返回 false 时窗口先不关。返回取消订阅的函数 */
  onCloseRequested(cb: () => boolean): () => void;
}

export const api: Backend = isTauri() ? tauriBackend() : webBackend();

/** Rust 命令失败时返回的是 Problem；其它异常（例如前端自己抛出的）包装成 failed */
export function toProblem(e: unknown): Problem {
  if (typeof e === "object" && e !== null && typeof (e as { kind?: unknown }).kind === "string") return e as Problem;
  return { kind: "failed", detail: e instanceof Error ? e.message : String(e) };
}
