// 简体中文词条。这里的 key 就是全部词条（MsgKey）：新增词条先加在这里，再补 en.ts（漏了 TypeScript 会报错）。
//
// 文案里的 {name} 会被参数替换；需要处理单复数等情况时写成函数。
import type { Msg } from "../lib/i18n.ts";

export default {
  "app.title": "Nife Remote 控制台",

  // 通用
  "login.subtitle": "登录后使用远程控制",
  "login.qr": "扫码登录",
  "login.password": "账号密码",
  "login.qr.alt": "登录小程序码",
  "login.qr.loading": "正在生成小程序码…",
  "login.qr.waiting": "等待扫码",
  "login.qr.scanHint": "用微信扫一扫，打开 Nife Remote 小程序并确认登录",
  "login.qr.scanned": "已扫码，请在手机上确认登录",
  "login.qr.confirmed": "登录成功",
  "login.qr.expired": "小程序码已过期，正在刷新…",
  "login.qr.canceled": "登录已取消",
  "login.qr.refresh": "刷新小程序码",
  "login.qr.left": "{n} 秒后失效",
  "login.qr.error": "小程序码加载失败",
  "mobile.keyboard": "键盘",
  "mobile.close": "收起键盘",
  "mobile.text": "输入文字，发送到远端",
  "mobile.send": "发送",
  "mobile.sent": "已发送",
  "mobile.more": "更多",
  "mobile.zoom": "缩放",
  "mobile.zoomReset": "复位缩放",
  "mobile.screen": "画面",
  "mobile.sound": "声音",
  "mobile.input": "输入",
  "mobile.rotate": "请横屏使用",
  "mobile.gestureHint": "单指点按左键（不移动光标），拖动移动鼠标；双指轻点右键，捏合缩放",
  "mobile.orientation": "屏幕方向",
  "mobile.portrait": "竖屏",
  "mobile.rotateRight": "右横",
  "mobile.rotateLeft": "左横",
  "login.noAuthHint": "这个安装包没有连上服务，请联系管理员获取正式版本。",
  "web.subtitle": "浏览器里的控制台",
  "web.noAccountHint": "网页版不需要账号登录：中转服务器是启动容器时配好的（NIFE_REMOTE_SERVER），直接开始、输入对方的控制码就能连。",
  "web.localName": "网页控制台",
  "web.start": "开始使用",
  "common.close": "关闭",
  "common.cancel": "取消",
  "common.back": "返回",
  "common.delete": "删除",
  "common.connecting": "连接中…",
  "common.disconnected": "已断开",
  "common.disconnect": "断开",
  "common.reconnecting": "正在重连…",
  "common.waiting": "等待对方上线",
  "common.approving": "等待对方同意",
  "common.thisComputer": "本机",

  // 窗口按钮（标题栏右侧）
  "window.minimize": "最小化",
  "window.maximize": "最大化",
  "window.restore": "向下还原",
  "window.close": "关闭控制台",
  // 服务器状态（标签栏右侧）
  "server.title": "中转服务器",
  "server.connected": "服务器已连接",
  "server.connecting": "正在连接服务器…",
  "server.disconnected": "服务器未连接",
  "server.short.connected": "在线",
  "server.short.connecting": "连接中",
  "server.short.offline": "离线",
  "server.address": "服务器地址",
  "server.retrying": "正在自动重试…",
  "server.retryLater": "稍后会自动重试",
  "server.notSet": "还没连上服务器：连上之后才能远程控制，这里不用设置",

  // 设置（标签栏右侧的齿轮）
  "menu.title": "设置",
  "menu.version": "v{version}",
  "menu.versionWeb": "v{version} · 网页控制台",
  "menu.name": "本机名称",
  "menu.nameHintWeb": "对方电脑上显示的控制端名称（NIFE_REMOTE_NAME）",
  "menu.language": "语言",
  "menu.network": "网络状态",
  "menu.quality": "画质",
  "menu.qualityHint": "新连接用这个画质；连上之后可以在会话工具栏里单独调",
  "menu.clearCache": "清理本地缓存",
  "menu.clearCacheHint": "临时文件和这台电脑上的显示偏好",
  "menu.cleared": "已清理 {size}",

  // 关闭控制台之前确认（被控端不受影响，别人还是能连本机）

  // 首页：本机的连接码
  "host.open": "去远程协助页查看设备ID",
  "host.controllersLine": "当前有 {n} 台设备正在控制此电脑",
  "host.expand": "展开：被控中",
  "host.backHome": "返回",
  "host.kickAll": "断开所有远控",
  "host.kickOne": "断开远控",
  "host.controllersTitle": "正在控制本机",
  "host.noControllers": "现在没有人在控制这台电脑",
  "host.tagRemote": "远程控制",
  "host.duration": "连接时长",
  "host.title": "本机连接码",
  "host.hint": "别人在新建连接里输入这个码就能连上这台电脑",
  "host.copy": "复制",
  "host.copied": "已复制",
  "host.connecting": "正在连接服务器…",
  "host.controllers": "正在被 {n} 个控制端控制",
  "host.pairingLabel": "配对码",
  "host.pairing": "配对码 {code}（第一次连接本机时要输入）",
  "host.pairingLocked": "配对已暂停（有人多次输错配对码）",
  "host.pairingEdit": "修改",
  "host.controlling": "本机被控中",
  "host.waiting": "等待别人连接本机",
  "sidebar.assist": "远程协助",
  "sidebar.startAssist": "开始协助",
  "sidebar.settings": "设置",
  "host.pairingInput": "配对码（6 位数字）",
  "host.pairingSave": "保存",
  "host.pairingCancel": "取消",
  "host.pairingInvalid": "配对码要是 6 位数字",

  // 新建连接
  "assist.verify.pairing": "仅使用配对码",
  "assist.verify.approval": "每次要本机同意",
  "assist.verify.open": "不需要验证",
  "assist.verifyTemp": "仅使用临时验证码",
  "assist.partnerId": "伙伴的设备ID",
  "assist.hide": "隐藏验证码",
  "assist.show": "显示验证码",
  "assist.star": "收藏",
  "assist.drop": "删除这条记录",
  "account.change": "修改密码",
  "account.oldPassword": "现在的密码",
  "account.newPassword": "新密码（至少 6 位）",
  "account.savePassword": "保存新密码",
  "account.passwordChanged": "密码已改，其它设备需要重新登录",
  "account.title": "登录 / 注册",
  "account.login": "登录",
  "account.register": "注册",
  "account.name": "账号名",
  "account.password": "密码（至少 6 位）",
  "account.hint": "账号保存在服务器上；本机只记登录凭证",
  "account.logout": "退出登录",
  "account.local": "本机账号",
  "account.wechat": "微信账号",
  "account.wechatName": "微信用户",
  "account.setPassword": "设置密码",
  "account.setPasswordHint": "这个账号还没有密码；设置后也可以在本页用密码登录",
  "assist.title": "远程协助",
  "assist.thisDevice": "本设备",
  "assist.allow": "允许他人远程协助",
  "assist.deviceId": "本设备ID",
  "assist.verify": "验证方式：",
  "assist.verifyBoth": "同时使用两种验证码",
  "assist.noPairing": "还没有配对码",
  "assist.verifyHint": "每次远控结束刷新",
  "assist.share": "复制并分享",
  "assist.copied": "已复制",
  "assist.partner": "远控伙伴设备",
  "assist.partnerHint": "通过其他设备的【设备ID】及【设备验证码】启动远程控制",
  "assist.partnerPlaceholder": "请输入设备ID",
  "assist.connect": "连接",
  "assist.connecting": "连接中…",
  "assist.recent": "最近连接",
  "assist.clearRecent": "清除记录",
  "assist.soon": "还没做（界面稿）",
  "device.refresh": "刷新",
  "device.delete": "删除",
  "title.notify": "通知",
  "title.account": "账号（还没做）",
  "title.menu": "菜单",
  "device.connectedOnce": "连接过",
  "device.open": "打开",
  "device.more": "更多",
  "device.online": "在线",
  "device.unknownState": "状态未知",
  "device.offline": "不在线",
  "device.close": "关闭",
  "device.show": "显示远程窗口",
  "device.connect": "连接",
  "device.bannerLive": "已连接",
  "device.bannerLiveHint": "本机正在控制这台电脑",
  "device.bannerIdle": "未连接",
  "device.bannerIdleHint": "点右边的按钮进入它的桌面",
  "device.disconnect": "断开远端",
  "device.liveTitle": "已建立远程连接",
  "device.idleTitle": "还没有连接",
  "device.tool.files": "文件传输",
  "device.tool.watch": "观看模式",
  "device.tool.terminal": "终端",
  "device.tool.ports": "端口转发",
  "device.quickStart": "快速启动",
  "device.add": "添加",
  "device.soon": "还没做（界面稿）",
  "connect.title": "连接到远程电脑",
  "connect.recent": "最近连接",
  "devices.unknown": "未知设备",
  "connect.hint": "打开对方电脑上 Nife Remote 托盘图标的菜单（右下角点右键），即可看到 6 位控制码",
  "connect.prefer": "优先使用 {codec}",
  "connect.busy": "正在连接…",
  "connect.waitServer": "等待服务器连接…",
  "connect.go": "连接",
  "connect.code": "控制码",
  "connect.quality": "画质",
  "connect.clear": "清空",
  "connect.pairing": "配对码",
  "connect.pairingHint": "对方托盘菜单里的 6 位配对码。配对之后这台电脑记住本机，下次不用再输",
  "connect.customQuality": "自定义画质",

  // 我的设备（新建连接页）
  "sidebar.sessions": "会话中",
  "devices.title": "我的设备",
  "devices.refresh": "刷新我的设备",
  "devices.hint": "同一账号下的设备",
  "devices.hintWeb": "网页版不显示账号设备",
  "devices.empty": "本账号下还没有其他设备",
  "devices.signIn": "登录后显示同一账号下的设备",
  "devices.thisDevice": "本机",
  "devices.unnamed": "未命名设备",
  "devices.search": "搜索名称或控制码",
  "devices.noMatch": "未找到匹配的设备",
  "devices.rename": "重命名",
  "devices.forget": "删除",
  "devices.removeTitle": "删除设备",
  "devices.removeAsk": "确定把 {name} 从“我的设备”里移除？它下次登录会重新出现。",
  "devices.open": "已打开",
  "devices.known": "我的设备：{name}",

  // 画质预设
  "preset.saver": "省流",
  "preset.saver.desc": "720p · 24fps · 1.2 Mbps，适合移动网络",
  "preset.balanced": "均衡",
  "preset.balanced.desc": "1080p · 30fps · 4 Mbps，办公首选",
  "preset.smooth": "流畅",
  "preset.smooth.desc": "1080p · 60fps · 8 Mbps，滚动与动画更顺滑",
  "preset.hd": "高清",
  "preset.hd.desc": "1440p · 60fps · 16 Mbps，设计/看图",
  "preset.native": "原画",
  "preset.native.desc": "原始分辨率 · 60fps · 30 Mbps，局域网",

  "codec.hint.h264": "兼容性最好",
  "codec.hint.h265": "同画质省 30~40% 带宽",
  "codec.hint.av1": "同画质省 40~50% 带宽（实验：有的电脑解不出来，会是黑屏）",

  // 画质面板
  "quality.title": "画质与带宽",
  "quality.preset": "预设",
  "quality.custom": "自定义",
  "quality.resolution": "分辨率上限",
  "quality.native": "原始",
  "quality.priority": "缩放优先",
  "quality.priority.latency": "低延迟",
  "quality.priority.latency.hint": "在对方的显卡上缩放，画面不经过 CPU：延迟和对方的 CPU 占用更低",
  "quality.priority.clarity": "文字清晰",
  "quality.priority.clarity.hint": "在对方的 CPU 上用更锐利的算法缩放，高分屏缩小时文字更清楚；延迟和 CPU 占用更高。不缩放时与低延迟相同",
  "quality.local": "本机显示",
  "quality.enhance": "画面增强",
  "quality.enhance.off": "关",
  "quality.enhance.low": "弱",
  "quality.enhance.medium": "中",
  "quality.enhance.high": "强",
  "quality.enhance.hint": "在这台电脑的显卡上把画面放大得更清楚、锐化文字边缘，不增加带宽；太强会让压缩的痕迹更明显。对所有连接生效",
  "quality.localCursor": "本地光标",
  "quality.localCursor.hint": "对方拖动、缩放窗口时会把光标画进画面里。打开：照样显示本机的光标，跟手不延迟；关闭：只看画面里的那个，不会有两个光标。对所有连接生效",
  "quality.fps": "帧率",
  "quality.bitrate": "码率上限",
  "quality.idleHint": "画面静止时几乎不占带宽",
  "quality.codec": "编码格式",
  "quality.noDecoder": "本机不支持硬件解码该格式",
  "quality.noEncoder": "对方电脑没有该格式的硬件编码器",
  "quality.adaptive": "自适应码率",
  "quality.adaptiveHint": "网络拥塞时自动降低码率，恢复后逐步回升",
  "quality.encoder": "当前编码器：{name}（{kind}） · {size}",
  "quality.hardware": "硬件",
  "quality.software": "软件",

  // 会话工具栏
  "session.hwEncoding": "硬件编码",
  "session.swEncoding": "软件编码",
  "session.syncTitle": "音画同步：画面为了与声音对齐而推迟的时间",
  "session.sync": "同步 +{ms} ms",
  "session.direct": "直连",
  "session.relayed": "中转",
  "session.pathTitle": "画面走的路：直连是两台设备之间打通的路，不经过服务器；中转经过服务器。两条路都通时自动选延迟低的那条",
  "session.switchDisplay": "切换显示器",
  "session.display": "显示器 {n}",
  "session.primary": "（主）",
  "session.quality": "画质",
  "session.controlCenter": "控制中心",
  "session.remoteComputer": "远程电脑",
  // 文件传输窗口（components/FileTransfer.tsx）
  "files.title": "文件传输",
  "files.local": "本机",
  "files.remote": "远程",
  "files.thisComputer": "本机",
  "files.send": "发送",
  "files.name": "名称",
  "files.modified": "修改日期",
  "files.type": "类型",
  "files.size": "大小",
  "files.folder": "文件夹",
  "files.up": "上一级",
  "files.home": "默认目录",
  "files.refresh": "刷新",
  "files.empty": "这个文件夹是空的",
  "files.waitHost": "正在连接对方电脑…",
  "files.tooMany": "还有 {n} 项没显示（进入子目录查看）",
  "files.jobs": "传输列表",
  "files.jobsCount": "已传输 {n} 个文件",
  "files.cancelAll": "全部取消",
  "files.clearDone": "清除完结任务",
  "files.status": "状态",
  "files.from": "发送路径",
  "files.to": "接收路径",
  "files.state.done": "已发送",
  "files.state.failed": "失败",
  "files.state.skipped": "已跳过",
  "files.state.running": "传输中",
  "files.places": "位置",
  "files.thisPc": "此电脑",
  "files.desktop": "桌面",
  "files.documents": "文档",
  "files.downloads": "下载",
  "files.pictures": "图片",
  "files.videos": "视频",
  "files.music": "音乐",
  "files.recent": "最近使用",
  "files.goPath": "输入路径或搜索",
  "files.pauseAll": "全部暂停",
  "files.startAll": "全部开始",
  "files.cancel": "取消",
  "files.remove": "移除",
  "files.state.paused": "已暂停",
  "files.state.cancelled": "已取消",
  "files.op": "操作",
  "files.select": "选择",
  "files.conflictTitle": "提示",
  "files.conflictAsk": "{name} 已存在，是否替换？",
  "files.skip": "跳过",
  "files.replace": "替换",
  "files.keepBoth": "保留两者",
  "ports.title": "端口转发",
  "ports.subtitle": "用到对方电脑上的服务时用：在这里开一个本机端口，接到对方的端口。",
  "ports.remote": "对方端口",
  "ports.local": "本机端口",
  "ports.auto": "自动",
  "ports.add": "添加",
  "ports.address": "本机地址",
  "ports.state": "状态",
  "ports.conns": "连接",
  "ports.traffic": "流量",
  "ports.start": "启动",
  "ports.stop": "停止",
  "ports.copy": "复制地址",
  "ports.copied": "已复制",
  "ports.empty": "还没有规则",
  "ports.emptyHint": "填两个端口，点“添加”，然后在本机访问那个地址。",
  "ports.state.idle": "未启动",
  "ports.state.starting": "正在连接",
  "ports.state.listening": "转发中",
  "ports.state.failed": "转发失败",
  "ports.onlyLoopback": "只监听本机（127.0.0.1），局域网里的其它电脑连不上。",
  "ports.needAccount": "两台设备要在同一个账号里，对方在线才能转发。",
  "session.noPicture": "对方还没有发送画面",
  "session.noPictureHint": "对方电脑可能锁屏、没有接显示器，或者采集失败",
  "session.scale": "画面大小",
  "session.fit": "适应窗口",
  "session.native": "原始大小",
  "session.pullOutHint": "松开：显示 {n} 单独开一个窗口",
  "session.mouseLockHint": "可在游戏里转视角时用 · 快捷键 Ctrl+Alt+Shift+M",
  "session.shortcuts": "发送快捷键",
  "session.clipboard": "剪贴板",
  "session.clipSync": "双向同步剪贴板",
  "session.clipType": "发送剪贴板",
  "session.clipTypeHint": "禁止粘贴的地方用",
  "session.sound": "声音",
  "session.soundMuted": "声音（已静音）",
  "session.playSound": "播放远程声音",
  "session.avSync": "音画同步",
  "session.mouseLock": "锁定鼠标",
  "session.mouseUnlock": "解除鼠标锁定",
  "session.mouseLocked": "鼠标已锁定，长按 Esc 解除",
  "session.toNative": "切换为原始大小（1:1）",
  "session.toFit": "切换为适应窗口",
  "session.fullscreen": "全屏",
  "session.exitFullscreen": "退出全屏",
  "session.disconnect": "断开连接",
  "session.reconnectFailed": "无法重新连接",
  "session.lost": "连接已断开",
  "session.ended": "会话已结束",
  "session.reconnect": "重新连接",
  "session.safety": "安全码 {code}",
  "session.safetyHint": "端到端加密。对方电脑的托盘里显示的安全码相同，就说明中间没有人",
  "session.close": "关闭",
  "session.reconnecting": "正在重新连接…",
  "session.connecting": "正在连接…",
  "session.waiting": "等待对方重新上线…",
  "session.approving": "等待 {name} 同意…",
  "session.approvingHint": "对方设备上弹出了连接请求，对方同意后开始",
  // 系统操作（对方是手机时的快捷键菜单）
  "action.back": "返回",
  "action.home": "主页",
  "action.recents": "最近任务",
  "action.notifications": "通知栏",
  "action.quickSettings": "快捷设置",
  "action.screenshot": "截屏",
  "action.lockScreen": "锁屏",
  "action.powerMenu": "电源菜单",
  "action.volumeUp": "音量 +",
  "action.volumeDown": "音量 −",
  "session.waitingHint": "对方已离线，重新上线后会自动连接",
  "session.attempt": "第 {n} 次尝试",
  "session.noClipboard": "本机剪贴板没有文本",
  "session.typed": "已键入 {n} 个字符",

  // 声音 / 音画同步提示
  "audio.jitter": "抖动缓冲 {ms} ms",
  "audio.remote": "对方电脑正在播放的声音",
  "sync.waiting": "等待对方播放声音后开始测量",
  "sync.audioLate": "未同步：声音比画面晚约 {ms} ms",
  "sync.videoLate": "未同步：画面比声音晚约 {ms} ms",
  "sync.wasAudioLate": "原本声音晚 {ms} ms",
  "sync.wasVideoLate": "原本画面晚 {ms} ms",
  "sync.audioDelayed": "已同步：声音多等 {ms} ms（{before}）",
  "sync.videoDelayed": "已同步：画面推迟 {ms} ms（{before}）",

  // 麦克风：把本机的麦克风发给对方（对方电脑上是虚拟麦克风 Steam Streaming Microphone）
  "mic.send": "本机麦克风",
  "mic.ready": "只在正在查看这个连接时发送",
  "mic.live": "正在发送",
  "mic.noDevice": "对方没有虚拟麦克风",
  "mic.busy": "另一个控制端正在用",
  "mic.noDeviceTip": "对方电脑要装 Steam 并用过一次 Steam 远程同乐（Remote Play）才会有这个虚拟麦克风",
  "mic.failed": "对方电脑打不开 Steam Streaming Microphone，正在重试：{detail}",
  "mic.local.unsupported": "这里不能采集麦克风（需要较新的 Chrome、Edge 或 Firefox）",
  "mic.local.denied": "没有允许使用麦克风：请在浏览器的网站设置或系统的隐私设置里允许",
  "mic.local.noDevice": "本机没有可用的麦克风",
  "mic.local.failed": "无法打开本机麦克风",

  // 快捷键
  "combo.winStart": "Win 开始菜单",
  "combo.altTab": "Alt + Tab 切换窗口",
  "combo.winD": "Win + D 显示桌面",
  "combo.winE": "Win + E 资源管理器",
  "combo.winR": "Win + R 运行",
  "combo.taskManager": "Ctrl + Shift + Esc 任务管理器",
  "combo.altF4": "Alt + F4 关闭窗口",
  "combo.printScreen": "PrintScreen 截图",
  "combo.super": "Super 活动/开始菜单",
  "combo.superD": "Super + D 显示桌面",
  "combo.terminal": "Ctrl + Alt + T 终端",
  "combo.altF2": "Alt + F2 运行命令",
  "combo.superL": "Super + L 锁屏",
  "combo.cmdTab": "Command + Tab 切换应用",
  "combo.spotlight": "Command + 空格 聚焦搜索",
  "combo.missionControl": "Control + ↑ 调度中心",
  "combo.forceQuit": "Command + Option + Esc 强制退出",
  "combo.cmdQ": "Command + Q 退出应用",
  "combo.lockMac": "Control + Command + Q 锁定屏幕",
  "combo.screenshotMac": "Command + Shift + 5 截屏",

  // 被控端发来的提示（类型，见 Rust 的 proto Notice）
  "notice.noDisplays": "对方电脑没有可采集的显示器",
  "notice.wayland": "对方电脑是 Wayland 桌面：目前只能采集和操作 X11（XWayland）程序。请在对方电脑的登录界面改用 X11（Xorg）会话",
  "notice.captureFailed": "对方电脑的屏幕采集失败，正在重试：{detail}",
  "notice.audioFailed": "对方电脑无法采集声音，正在重试：{detail}",
  // 对方是 Mac 且缺少系统权限（两项都已授予时控制台直接撤下提示，不会显示）
  "notice.missingPermissions": (p) =>
    p.screen && p.input
      ? "对方 Mac 没有允许 Nife Remote 使用“屏幕与系统录音”和“辅助功能”：看不到画面、听不到声音，也不能操作。需要那台电脑的用户在“系统设置 → 隐私与安全性”里允许这两项，然后重新打开 Nife Remote"
      : p.input
        ? "对方 Mac 没有允许 Nife Remote 使用“辅助功能”，不能操作键盘和鼠标。需要那台电脑的用户在“系统设置 → 隐私与安全性 → 辅助功能”里允许 Nife Remote"
        : "对方 Mac 没有允许 Nife Remote 使用“屏幕与系统录音”，看不到画面，也听不到声音。需要那台电脑的用户在“系统设置 → 隐私与安全性 → 屏幕与系统录音”里允许 Nife Remote，然后重新打开 Nife Remote",
  // 本机产生的提示
  "notice.h264Undecodable": "本机无法解码 H.264 画面",
  "notice.codecFallback": "本机无法解码 {codec} 画面，已改用 {to}",
  "notice.noOpus": "本机不支持 Opus 解码，无法播放远程声音",
  // 网页版用不了时的说明
  "web.insecure.title": "请通过 HTTPS 打开",
  "web.insecure.body": "浏览器只在安全的页面（HTTPS 或 localhost）上提供视频解码等功能。这个端口同样支持 HTTPS：",
  "web.insecure.cert": "使用的是自签名证书，浏览器第一次会提示连接不安全，选择继续访问即可。",
  "web.unsupported.title": "不支持这个浏览器",
  "web.unsupported.body": "控制台需要 WebCodecs 视频解码，请使用较新版本的 Chrome、Edge、Safari 或 Firefox。",

  // 问题（类型，见 Rust 的 problem.rs）：与中转服务器的连接
  "problem.serverUnreachable": "无法连接服务器，请检查网络后重试",
  "problem.certMismatch": "无法验证服务器身份，连接已中断。请稍后重试，问题持续请联系管理员",
  "problem.incompatible": (p) =>
    Number(p.server) > Number(p.client) ? "与服务器版本不兼容：服务器较新，请更新 Nife Remote" : "与服务器版本不兼容：服务器较旧，请更新服务器",
  "problem.serverLost": "与服务器的连接已断开，正在重新连接",
  "problem.noServer": "尚未获取到服务器地址，请稍后重试",
  // 连接被控端
  "problem.notConnected": "尚未连接到服务器，请稍候重试",
  "problem.invalidCode": "控制码应为 6 位数字",
  "problem.codeNotFound": "控制码不存在或对方不在线",
  "problem.rateLimited": "尝试过于频繁，请稍后再试",
  "problem.hostBusy": "对方当前会话数已满",
  "problem.serverTimeout": "服务器响应超时",
  "problem.hostOffline": "对方已离线",
  // 端到端加密（见 Rust 的 nife_remote_proto::handshake）
  "problem.hostKeyChanged": "对方设备的安全凭据已变化，可能是重装了 Nife Remote。确认是对方本人操作后，输入对方当前的配对码重新连接",
  "problem.pairingFailed": "配对码不对，请核对对方托盘菜单里的配对码",
  "problem.pairingUnavailable": "对方已暂时停止配对，请对方更换配对码后重试",
  "problem.peerIncompatible": (p) =>
    Number(p.peer) > Number(p.ours) ? "与对方电脑的版本不兼容：对方较新，请更新本机的 Nife Remote" : "与对方电脑的版本不兼容：对方较旧，请对方更新 Nife Remote",
  // 会话
  "problem.hostEnded": "对方结束了会话",
  "problem.hostUnresponsive": "对方电脑无响应",
  "problem.kicked": "对方断开了你的连接",
  "problem.codeChanged": "对方更换了控制码",
  "problem.declined": "对方拒绝了连接请求",
  "problem.unanswered": "对方一直没有回应连接请求",
  "problem.sessionEnded": "会话已结束",
  // 其它
  "problem.noSession": "会话不存在",
  "problem.noClipboardText": "本机剪贴板没有文本",
  "problem.failed": "操作失败，请稍后重试",
  "problem.failedDetail": "操作失败：{detail}",
  "problem.account": (p) => {
    switch (p.code) {
      case "wrong_password":
        return "密码不正确";
      case "no_such_user":
        return "账号不存在";
      case "no_password":
        return "这个账号用微信扫码登录，不需要密码";
      case "bad_password":
        return "密码长度要 6–128 位";
      case "too_many_users":
        return "服务器账号数量已达上限";
      case "too_many_attempts":
        return "尝试太多次，请一分钟后再试";
      case "qr_not_found":
      case "qr_expired":
        return "小程序码已过期或不存在，请刷新";
      case "qr_used":
        return "这个小程序码已经用过了";
      case "qr_canceled":
        return "登录已取消";
      case "qr_busy":
        return "小程序码正在确认，请稍候";
      case "too_many_tickets":
        return "操作太频繁，请稍后再试";
      case "bad_code":
      case "wx_invalid_code":
        return "微信登录凭证无效，请重新扫码";
      case "wx_rate_limited":
        return "微信登录太频繁，请稍后再试";
      case "wx_risky":
        return "微信认为这次登录有风险，已阻止";
      case "wx_unavailable":
        return "微信服务暂时不可用，请稍后再试";
      case "wx_not_configured":
        return "服务器还没配置微信登录，请联系管理员";
      case "wx_mock":
        return "服务器在本地 mock 模式，不能生成真实小程序码";
      case "wx_code_page_invalid":
        return "小程序还没有发布“确认登录”页面，请先发布新版小程序";
      case "wx_code_failed":
        return "小程序码生成失败，请稍后重试";
      case "wx_code_unavailable":
        return "暂时连不上微信，无法生成小程序码";
      case "wx_credentials_invalid":
        return "微信 AppID / AppSecret 无效，请检查服务器配置";
      case "wx_token_failed":
        return "微信 access_token 获取失败，请稍后重试";
      case "name_taken":
        return "该账号名已被使用";
      case "bad_name":
        return "账号名只能包含字母、数字和 _ - .";
      case "bad_token":
        return "登录状态已失效，请重新登录";
      case "not_signed_in":
        return "请先登录";
      case "no_service":
        return "当前版本无法登录，请联系管理员";
      default:
        return "操作失败，请稍后重试";
    }
  },
  "problem.consoleLost": "与控制台服务的连接已断开，请重新打开控制台",
  "problem.clipboardBlocked": "浏览器未授权剪贴板权限，请在网站设置中允许",
} satisfies Record<string, Msg>;
