//! 路由器端口映射：打洞之前先请路由器把直连用的端口映射到公网。
//!
//! 打洞只在“NAT 不是对称型、且对方能先发包”时才通（见 [`crate::direct`]）。如果路由器支持，
//! 把本机连中转用的那个端口（UDP）直接映射到公网，控制端就**不依赖打洞**也能连过来——被控端
//! 即使在对称 NAT 后面也通。这里并行试三种路由器上常见的协议，谁先成功用谁：
//!
//! * **NAT-PMP**（RFC 6886）：往局域网网关的 UDP 5351 发 12 字节的请求，简单、快；
//! * **PCP**（RFC 6887）：同样发往网关的 UDP 5351，NAT-PMP 的后继；回答里就带着公网地址和映射到的端口；
//! * **UPnP-IGD**：SSDP 组播发现 + SOAP `AddPortMapping`，家用路由器支持得最广。
//!
//! NAT-PMP 和 PCP 共用 UDP 5351：同一个端口可能由两种服务之一应答，靠版本号区分（NAT-PMP 是 0，
//! PCP 是 2），各自的解析器只认自己的版本，不会弄混。
//!
//! 映射结果缓存起来（[`cached_wan_addrs`]，非阻塞读），被控端的候选地址会把它附上（见
//! [`crate::direct::host`]）。路由器的 WAN 地址不是真正的公网 IP（运营商级 NAT / CGNAT，比如
//! 100.64.0.0/10、或者还是内网地址）说明路由器上面还有一层 NAT，映射从公网到不了——这时
//! [`cached_wan_addrs`] 返回空，并记一条日志。
//!
//! # 隐私与清理
//!
//! 映射带租约（请求 [`LEASE_SECS`] 秒），到期不续就自动失效；后台任务每隔 [`RENEW`] 续一次，
//! 并重新推导网关和 WAN 地址（换网络、换网关会自动跟上）。映射的只是直连用的那一个 UDP 端口，
//! 而且那条连接本来就有端到端加密和证书固定（见 [`crate::direct::tls`]），开着映射的端口和打洞
//! 打通的端口暴露面一样。不想要可以在配置里关掉（`LinkConfig::portmap`，对应 config.toml 的
//! `portmap`）。
//!
//! # 局限
//!
//! * NAT-PMP 和 PCP 的网关按“本机 IP 所在网段的 `.1`”猜（绝大多数家用路由器如此）；猜错了它们
//!   只是没回应，UPnP 不受影响（它靠组播发现，不需要知道网关）。
//! * UPnP 的设备描述按标准的 `<service>…</service>` 结构解析；个别写得不规范的路由器可能找不到。
//! * 申请映射的外部端口就是本机端口（临时端口，一般都空着）；被占用时 `AddPortMapping` 会失败，
//!   这一轮就不附映射地址，打洞照常。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use rand::RngCore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;
use tracing::{debug, info};

use crate::direct::{PUBLIC_V4, route_ip};
use crate::tasks::OwnedTask;

/// NAT-PMP 请求发往网关的 UDP 端口（RFC 6886）
const NATPMP_PORT: u16 = 5351;
/// PCP 请求发往网关的 UDP 端口（RFC 6887，和 NAT-PMP 同端口，靠版本区分）
const PCP_PORT: u16 = 5351;
/// PCP 协议版本（RFC 6887 规定是 2）
const PCP_VERSION: u8 = 2;
/// PCP 的 MAP 操作码（RFC 6887 §19.2）
const PCP_OPCODE_MAP: u8 = 1;
/// PCP 里 UDP 的 IANA 协议号
const PCP_PROTOCOL_UDP: u8 = 17;
/// SSDP 组播地址和端口（UPnP 设备发现）
const SSDP_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
/// 请求的映射租约（秒）。到期不续自动失效；后台任务会赶在到期前续
const LEASE_SECS: u32 = 3600;
/// 后台任务多久重跑一次：续映射、重新推导网关和 WAN 地址（换网络自动跟上）
const RENEW: Duration = Duration::from_secs(600);
/// 映射结果多久之内算“新鲜”（超过就当作没有，宁可少附一个候选地址）
const FRESH: Duration = Duration::from_secs(900);
/// 单个协议尝试的总时限
const ATTEMPT: Duration = Duration::from_secs(4);
/// UPnP 设备描述的读取上限（防止异常大的响应占内存）
const MAX_HTTP: usize = 512 * 1024;

/// 映射是用哪个协议做成的（只用于日志）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    NatPmp,
    Pcp,
    Upnp,
}

/// 一次成功的映射
#[derive(Clone, Debug)]
struct PortMap {
    /// 路由器的 WAN 地址（它自己看到的公网 IPv4）
    wan: Ipv4Addr,
    /// 映射出去的外部端口（= 本机连中转的端口）
    port: u16,
    stored_at: Instant,
}

static STATE: OnceLock<RwLock<Option<PortMap>>> = OnceLock::new();

fn state() -> &'static RwLock<Option<PortMap>> {
    STATE.get_or_init(|| RwLock::new(None))
}

/// 一个 IPv4 是不是“真正的公网地址”——能不能从公网直接拨到。
///
/// 排除：本网段 0/8、回环 127/8、链路本地 169.254/16、RFC 1918 内网（10/8、172.16/12、
/// 192.168/16）、运营商级 NAT 100.64.0.0/10、基准/Fake-IP 198.18.0.0/15、组播和保留 224/4。
/// 路由器的 WAN 地址落在这里面任何一段，就说明它上面还有 NAT，映射从公网到不了。
pub fn is_routable_wan_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if o[0] == 0 || o[0] == 127 || (o[0] == 169 && o[1] == 254) {
        return false;
    }
    if o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168) {
        return false;
    }
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return false;
    }
    if o[0] == 198 && (18..=19).contains(&o[1]) {
        return false;
    }
    o[0] < 224
}

/// 现在能不能用映射出来的 WAN 地址直连：有、还新鲜、且 WAN 是真正的公网地址。
/// 给 [`crate::direct`] 的候选地址用（非阻塞）。
pub fn cached_wan_addrs() -> Vec<SocketAddr> {
    let Ok(guard) = state().read() else {
        return Vec::new();
    };
    let Some(m) = guard.as_ref() else {
        return Vec::new();
    };
    if m.stored_at.elapsed() >= FRESH || !is_routable_wan_ipv4(m.wan) {
        return Vec::new();
    }
    vec![SocketAddr::new(IpAddr::V4(m.wan), m.port)]
}

/// 路由器报告的 WAN 地址（新鲜的话），给诊断 / 和服务器看到的地址比对用
pub fn external_wan_ipv4() -> Option<Ipv4Addr> {
    let Ok(guard) = state().read() else {
        return None;
    };
    guard
        .as_ref()
        .filter(|m| m.stored_at.elapsed() < FRESH)
        .map(|m| m.wan)
}

/// 清空缓存（换了网络、或者想立刻重来一轮时用）
pub fn invalidate() {
    if let Ok(mut guard) = state().write() {
        *guard = None;
    }
}

/// 开始后台映射：立刻给 `local_port`（UDP）做一轮映射，之后每隔 [`RENEW`] 续一次。
/// 返回的任务丢掉就停止。
pub fn spawn(local_port: u16) -> OwnedTask<()> {
    OwnedTask(tokio::spawn(async move {
        loop {
            refresh(local_port).await;
            tokio::time::sleep(RENEW).await;
        }
    }))
}

/// 跑一轮：推导本机 IPv4 和网关，并行试 NAT-PMP 和 UPnP，把成功的结果存进缓存
async fn refresh(local_port: u16) {
    let Some(IpAddr::V4(local_v4)) = route_ip(PUBLIC_V4) else {
        debug!("portmap: 没有往公网的 IPv4 路由，跳过端口映射");
        store(None);
        return;
    };
    let gateway = lan_gateway(local_v4);
    let (natpmp, pcp, upnp) = tokio::join!(
        timeout(ATTEMPT, natpmp(gateway, local_v4, local_port)),
        timeout(ATTEMPT, pcp(gateway, local_v4, local_port)),
        timeout(ATTEMPT, upnp(local_v4, local_port)),
    );
    // NAT-PMP 快、包小，先认它；再 PCP；最后 UPnP
    let (wan, port, method) = if let Some((w, p)) = natpmp.ok().flatten() {
        (w, p, Method::NatPmp)
    } else if let Some((w, p)) = pcp.ok().flatten() {
        (w, p, Method::Pcp)
    } else if let Some((w, p)) = upnp.ok().flatten() {
        (w, p, Method::Upnp)
    } else {
        debug!(%gateway, "portmap: NAT-PMP、PCP 和 UPnP 都没有应答");
        store(None);
        return;
    };
    if !is_routable_wan_ipv4(wan) {
        info!(
            %wan,
            "portmap: 路由器的 WAN 地址不是公网 IP（运营商 NAT / CGNAT），映射从公网到不了，不附直连地址"
        );
        store(None);
        return;
    }
    info!(%wan, port, ?method, "portmap: 已在路由器上映射直连端口");
    store(Some(PortMap {
        wan,
        port,
        stored_at: Instant::now(),
    }));
}

fn store(m: Option<PortMap>) {
    if let Ok(mut guard) = state().write() {
        *guard = m;
    }
}

/// 本机 IP 所在网段的 `.1`：绝大多数家用路由器的地址
fn lan_gateway(local: Ipv4Addr) -> Ipv4Addr {
    let o = local.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 1)
}

/// 优先绑到本机 IPv4（组播 / 单播都从这个网卡出去，多网卡时不会走错口）；绑不上就绑任意地址
async fn bind_udp(prefer: Ipv4Addr) -> Option<UdpSocket> {
    match UdpSocket::bind((prefer, 0)).await {
        Ok(s) => Some(s),
        Err(_) => UdpSocket::bind("0.0.0.0:0").await.ok(),
    }
}

// ───────────────────────────── NAT-PMP（RFC 6886） ─────────────────────────────

/// NAT-PMP 请求：12 字节，全部网络字节序。`opcode` 0 = 问外部地址，1 = 映射 UDP
fn natpmp_request(opcode: u8, internal: u16, suggested: u16, lifetime: u32) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = 0; // version
    b[1] = opcode;
    // b[2..4] reserved = 0
    b[4..6].copy_from_slice(&internal.to_be_bytes());
    b[6..8].copy_from_slice(&suggested.to_be_bytes());
    b[8..12].copy_from_slice(&lifetime.to_be_bytes());
    b
}

/// 解析“外部地址”回答（opcode 128）：成功时给出路由器的 WAN IPv4
fn natpmp_parse_address(resp: &[u8]) -> Option<Ipv4Addr> {
    if resp.len() < 12 || resp[0] != 0 || resp[1] != 128 {
        return None;
    }
    if u16::from_be_bytes([resp[2], resp[3]]) != 0 {
        return None; // result code 非 0 = 失败
    }
    Some(Ipv4Addr::new(resp[8], resp[9], resp[10], resp[11]))
}

/// 解析“映射 UDP”回答（opcode 129）：成功时给出实际映射到的外部端口
fn natpmp_parse_map(resp: &[u8]) -> Option<u16> {
    if resp.len() < 16 || resp[0] != 0 || resp[1] != 129 {
        return None;
    }
    if u16::from_be_bytes([resp[2], resp[3]]) != 0 {
        return None;
    }
    Some(u16::from_be_bytes([resp[10], resp[11]]))
}

/// 往网关问外部地址 + 映射 UDP 端口，两个回答都要拿到才算成功
async fn natpmp(gateway: Ipv4Addr, local: Ipv4Addr, local_port: u16) -> Option<(Ipv4Addr, u16)> {
    let sock = bind_udp(local).await?;
    let dst = SocketAddr::new(IpAddr::V4(gateway), NATPMP_PORT);
    let addr_req = natpmp_request(0, 0, 0, 0);
    let map_req = natpmp_request(1, local_port, local_port, LEASE_SECS);
    let _ = sock.send_to(&addr_req, dst).await;
    let _ = sock.send_to(&map_req, dst).await;
    // RFC 建议 250ms 没回应就重发；这里发两轮、收一会儿
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = sock.send_to(&addr_req, dst).await;
    let _ = sock.send_to(&map_req, dst).await;
    let mut wan = None;
    let mut port = None;
    let mut buf = [0u8; 32];
    for _ in 0..6 {
        if wan.is_some() && port.is_some() {
            break;
        }
        if let Ok(Ok((n, src))) = timeout(Duration::from_millis(200), sock.recv_from(&mut buf)).await
            && src.ip() == IpAddr::V4(gateway)
        {
            wan = wan.or_else(|| natpmp_parse_address(&buf[..n]));
            port = port.or_else(|| natpmp_parse_map(&buf[..n]));
        }
    }
    match (wan, port) {
        (Some(w), Some(p)) => Some((w, p)),
        _ => None,
    }
}

// ───────────────────────────── PCP（RFC 6887） ─────────────────────────────

/// PCP 的 MAP 请求：60 字节 = 24 字节公共头 + 36 字节 MAP 专用。
/// 头 4 字节是 Version(8) + R(1)=0 + Opcode(7)=MAP + Reserved(16)；接着 Requested Lifetime(32)
/// 和客户 IP（128 位，IPv4 写成 IPv4-mapped：前 80 位 0、次 16 位全 1、后 32 位是地址）。
/// MAP 专用部分：nonce(96) + Protocol(8)=UDP + Reserved(24) + 内部端口(16) + 建议外部端口(16) + 建议外部 IP(128，全 0)。
fn pcp_map_request(
    nonce: &[u8; 12],
    local: Ipv4Addr,
    internal_port: u16,
    suggested_port: u16,
    lifetime: u32,
) -> [u8; 60] {
    let mut b = [0u8; 60];
    b[0] = PCP_VERSION; // Version（整个第一字节）
    b[1] = PCP_OPCODE_MAP; // R(1 位)=0 | Opcode(7 位)=MAP
    // b[2..4] Reserved (16 位) = 0
    b[4..8].copy_from_slice(&lifetime.to_be_bytes());
    // 客户 IP（b[8..24]）：IPv4-mapped
    b[18] = 0xFF;
    b[19] = 0xFF;
    b[20..24].copy_from_slice(&local.octets());
    // MAP 专用
    b[24..36].copy_from_slice(nonce); // Mapping Nonce (96 位)
    b[36] = PCP_PROTOCOL_UDP; // Protocol
    // b[37..40] Reserved (24 位) = 0
    b[40..42].copy_from_slice(&internal_port.to_be_bytes());
    b[42..44].copy_from_slice(&suggested_port.to_be_bytes());
    // b[44..60] Suggested External IP (128 位) = 全 0（没有偏好）
    b
}

/// 解析 PCP 的 MAP 回答：版本、R=1、opcode、结果码、nonce 都得对上；成功时返回 (WAN, 映射到的外部端口)。
/// WAN 地址在回答的 Assigned External IP（128 位，IPv4-mapped）的最后 4 字节。不是 PCP v2 的回答
/// （比如 NAT-PMP 的）在版本那一步就被挡掉
fn pcp_parse_map(resp: &[u8], nonce: &[u8; 12]) -> Option<(Ipv4Addr, u16)> {
    if resp.len() < 60 || resp[0] != PCP_VERSION {
        return None;
    }
    if resp[1] & 0x80 == 0 {
        return None; // R 必须是 1（回答）
    }
    if resp[1] & 0x7F != PCP_OPCODE_MAP {
        return None; // opcode 必须是 MAP
    }
    if resp[3] != 0 {
        return None; // 结果码非 0 = 失败
    }
    if resp[24..36] != *nonce {
        return None; // nonce 对不上（别人的或旧的回答）
    }
    // Assigned External IP (b[44..60]) 得是 IPv4-mapped：前 80 位全 0、次 16 位全 1
    if resp[44..54] != [0u8; 10] || resp[54] != 0xFF || resp[55] != 0xFF {
        return None; // 不是 IPv4（可能是 IPv6，这里不管）
    }
    let wan = Ipv4Addr::new(resp[56], resp[57], resp[58], resp[59]);
    let port = u16::from_be_bytes([resp[42], resp[43]]);
    Some((wan, port))
}

/// 往网关发 PCP MAP 请求（请它映射 UDP `local_port`），等回答。发两轮、收一会儿（和 NAT-PMP 一样）
async fn pcp(gateway: Ipv4Addr, local: Ipv4Addr, local_port: u16) -> Option<(Ipv4Addr, u16)> {
    let sock = bind_udp(local).await?;
    let dst = SocketAddr::new(IpAddr::V4(gateway), PCP_PORT);
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    // 建议的外部端口就是本机端口（空着的话路由器一般照映射）；不行就用回答里给的
    let req = pcp_map_request(&nonce, local, local_port, local_port, LEASE_SECS);
    let _ = sock.send_to(&req, dst).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = sock.send_to(&req, dst).await;
    let mut result = None;
    let mut buf = [0u8; 96];
    for _ in 0..6 {
        if result.is_some() {
            break;
        }
        if let Ok(Ok((n, src))) = timeout(Duration::from_millis(200), sock.recv_from(&mut buf)).await
            && src.ip() == IpAddr::V4(gateway)
        {
            result = pcp_parse_map(&buf[..n], &nonce);
        }
    }
    result
}

// ───────────────────────────── UPnP-IGD（SSDP + SOAP） ─────────────────────────────

/// SSDP 组播发现互联网关，返回候选设备描述地址（可能多个）
async fn ssdp_discover(local: Ipv4Addr) -> Vec<String> {
    let Some(sock) = bind_udp(local).await else {
        return Vec::new();
    };
    let req = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nMX: 2\r\n\r\n";
    for _ in 0..2 {
        let _ = sock.send_to(req.as_bytes(), SSDP_ADDR).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let mut locs = Vec::new();
    let mut buf = [0u8; 2048];
    for _ in 0..8 {
        if let Ok(Ok((n, _))) = timeout(Duration::from_millis(200), sock.recv_from(&mut buf)).await
            && let Some(loc) = parse_location(&buf[..n])
            && !locs.contains(&loc)
        {
            locs.push(loc);
            if locs.len() >= 4 {
                break;
            }
        }
    }
    locs
}

/// 从 SSDP 回答里取 `LOCATION:` 头
fn parse_location(resp: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(resp);
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("LOCATION") && !v.trim().is_empty() {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// 拆 `http://host:port/path` 成 (host, port, path)；只支持 http（UPnP 设备描述都是 http）
fn parse_http_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(80)),
        None => (authority.to_string(), 80),
    };
    if host.is_empty() {
        return None;
    }
    Some((host, port, path.to_string()))
}

/// 把 controlURL 解析成 (host, port, path)：相对路径拼在设备描述地址的 host:port 上
fn resolve_control(base: &str, control: &str) -> Option<(String, u16, String)> {
    if control.starts_with("http://") {
        return parse_http_url(control);
    }
    let (host, port, _) = parse_http_url(base)?;
    let path = if control.starts_with('/') {
        control.to_string()
    } else {
        format!("/{control}")
    };
    Some((host, port, path))
}

/// 取 `<tag>…</tag>` 里的文本（第一个出现的）
fn tag_value(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)? + open.len();
    let gt = xml[start..].find('>')? + start;
    let close = format!("</{tag}>");
    let end = xml[gt + 1..].find(&close)? + gt + 1;
    Some(xml[gt + 1..end].trim().to_string())
}

/// 在设备描述里找 WANIPConnection / WANPPPConnection 服务，返回 (serviceType, controlURL)
fn find_wan_service(xml: &str) -> Option<(String, String)> {
    for block in xml.split("<service>").skip(1) {
        let block = block.split("</service>").next().unwrap_or("");
        let Some(service_type) = tag_value(block, "serviceType") else {
            continue;
        };
        if service_type.contains("WANIPConnection") || service_type.contains("WANPPPConnection") {
            let control = tag_value(block, "controlURL")?;
            return Some((service_type, control));
        }
    }
    None
}

/// 发一个 HTTP 请求，返回 (状态码, 响应体)。读到一个 `\r\n\r\n` 分隔的头 + 体为止
async fn http_round_trip(req: &[u8], host: &str, port: u16) -> Option<(u16, String)> {
    let stream = timeout(Duration::from_secs(2), TcpStream::connect((host, port)))
        .await
        .ok()?
        .ok()?;
    stream.set_nodelay(true).ok()?;
    let mut stream = stream;
    stream.write_all(req).await.ok()?;
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        match timeout(Duration::from_secs(2), stream.read(&mut chunk)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_HTTP {
                    break;
                }
            }
            _ => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, body.to_string()))
}

/// SOAP 信封：`action` 的参数包在 `body` 里
fn soap_envelope(service_type: &str, action: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\r\n<s:Body>\r\n<u:{action} xmlns:u=\"{service_type}\">\r\n{body}\r\n</u:{action}>\r\n</s:Body>\r\n</s:Envelope>"
    )
}

/// 发一个 SOAP 请求，返回 (状态码, 响应体)
async fn soap(
    host: &str,
    port: u16,
    path: &str,
    service_type: &str,
    action: &str,
    body: &str,
) -> Option<(u16, String)> {
    let envelope = soap_envelope(service_type, action, body);
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSoapAction: \"{service_type}#{action}\"\r\nContent-Length: {}\r\nConnection: close\r\nUser-Agent: nife-remote\r\n\r\n{envelope}",
        envelope.len()
    );
    http_round_trip(req.as_bytes(), host, port).await
}

/// `AddPortMapping` 成功没有：2xx 且没有 UPnP 错误。错误码 718（ConflictInMappingEntry）
/// 说明这条映射已经在了，也算成功（申请的外部端口就是本机端口，已知）
fn soap_ok(status: u16, body: &str) -> bool {
    if let Some(code) = tag_value(body, "errorCode") {
        return code.trim() == "718";
    }
    (200..300).contains(&status)
}

/// UPnP-IGD：发现 → 取设备描述 → AddPortMapping(UDP) → GetExternalIP，返回 (WAN, 外部端口)
async fn upnp(local: Ipv4Addr, local_port: u16) -> Option<(Ipv4Addr, u16)> {
    for loc in ssdp_discover(local).await {
        let Some(desc) = http_get(&loc).await else {
            continue;
        };
        let Some((service_type, control)) = find_wan_service(&desc) else {
            continue;
        };
        let Some((host, port, path)) = resolve_control(&loc, &control) else {
            continue;
        };
        let add_body = format!(
            "<NewRemoteHost></NewRemoteHost>\r\n<NewExternalPort>{local_port}</NewExternalPort>\r\n<NewProtocol>UDP</NewProtocol>\r\n<NewInternalPort>{local_port}</NewInternalPort>\r\n<NewInternalClient>{local}</NewInternalClient>\r\n<NewEnabled>1</NewEnabled>\r\n<NewPortMappingDescription>nife-remote</NewPortMappingDescription>\r\n<NewLeaseDuration>{LEASE_SECS}</NewLeaseDuration>"
        );
        let Some((status, resp)) = soap(&host, port, &path, &service_type, "AddPortMapping", &add_body).await else {
            continue;
        };
        if !soap_ok(status, &resp) {
            debug!(%status, "upnp: AddPortMapping 被拒");
            continue;
        }
        // 外部端口就是申请的那个（本机端口）；再问一次 WAN 地址。问不到就换下一台路由器（映射带租约，会自清理）
        let Some((_, resp)) = soap(&host, port, &path, &service_type, "GetExternalIP", "").await else {
            continue;
        };
        let Some(wan) = tag_value(&resp, "NewExternalIP").and_then(|s| s.parse().ok()) else {
            continue;
        };
        return Some((wan, local_port));
    }
    None
}

async fn http_get(url: &str) -> Option<String> {
    let (host, port, path) = parse_http_url(url)?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: nife-remote\r\nConnection: close\r\n\r\n"
    );
    let (_, body) = http_round_trip(req.as_bytes(), &host, port).await?;
    Some(body)
}

// ───────────────────────────── 测试 ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routable_wan_rejects_private_and_special() {
        // 内网 / 回环 / 链路本地
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(10, 0, 0, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(172, 16, 5, 5)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(127, 0, 0, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(169, 254, 1, 1)));
        // 运营商级 NAT
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(100, 127, 255, 254)));
        // Fake-IP / TUN
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(198, 19, 1, 1)));
        // 组播 / 保留
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(224, 0, 0, 1)));
        assert!(!is_routable_wan_ipv4(Ipv4Addr::new(240, 0, 0, 1)));
        // 真正的公网
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(116, 25, 1, 1)));
        // 边界：100.63 和 100.128 不是 CGNAT；172.15 / 172.32 不是内网
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(100, 63, 0, 1)));
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(172, 15, 0, 1)));
        assert!(is_routable_wan_ipv4(Ipv4Addr::new(172, 32, 0, 1)));
    }

    #[test]
    fn natpmp_request_layout() {
        let req = natpmp_request(1, 4433, 4433, 3600);
        assert_eq!(req[0], 0); // version
        assert_eq!(req[1], 1); // opcode = map UDP
        assert_eq!(&req[4..6], &4433u16.to_be_bytes());
        assert_eq!(&req[6..8], &4433u16.to_be_bytes());
        assert_eq!(&req[8..12], &3600u32.to_be_bytes());
    }

    #[test]
    fn natpmp_parses_success_and_failure() {
        // 外部地址回答：version 0, opcode 128, result 0, epoch, ip
        let mut addr = [0u8; 12];
        addr[1] = 128;
        addr[8..12].copy_from_slice(&[93, 184, 216, 34]);
        assert_eq!(
            natpmp_parse_address(&addr),
            Some(Ipv4Addr::new(93, 184, 216, 34))
        );
        // result 非 0 → None
        let mut bad = addr;
        bad[2] = 2; // Not Authorized
        assert_eq!(natpmp_parse_address(&bad), None);
        // opcode 不对 → None
        let mut wrong_op = addr;
        wrong_op[1] = 129;
        assert_eq!(natpmp_parse_address(&wrong_op), None);

        // 映射回答：version 0, opcode 129, result 0, epoch, internal, external, lifetime
        let mut map = [0u8; 16];
        map[1] = 129;
        map[8..10].copy_from_slice(&4433u16.to_be_bytes());
        map[10..12].copy_from_slice(&4433u16.to_be_bytes());
        assert_eq!(natpmp_parse_map(&map), Some(4433));
        let mut map_bad = map;
        map_bad[3] = 1; // result 非 0
        assert_eq!(natpmp_parse_map(&map_bad), None);
    }

    /// 构一个成功的 PCP MAP 回答（外部端口 4433、WAN 1.2.3.4）
    fn pcp_test_response(nonce: &[u8; 12]) -> [u8; 60] {
        let mut b = [0u8; 60];
        b[0] = 2; // Version
        b[1] = 0x81; // R=1 | Opcode=1 (MAP)
        // b[3] Result Code = 0（成功）
        b[24..36].copy_from_slice(nonce);
        b[36] = 17; // Protocol UDP
        b[40..42].copy_from_slice(&4433u16.to_be_bytes()); // Internal Port
        b[42..44].copy_from_slice(&4433u16.to_be_bytes()); // Assigned External Port
        // Assigned External IP (b[44..60])：IPv4-mapped 1.2.3.4
        b[54] = 0xFF;
        b[55] = 0xFF;
        b[56..60].copy_from_slice(&[1, 2, 3, 4]);
        b
    }

    #[test]
    fn pcp_request_layout() {
        let nonce = [7u8; 12];
        let req = pcp_map_request(&nonce, Ipv4Addr::new(192, 168, 1, 50), 4433, 4433, 3600);
        assert_eq!(req.len(), 60);
        assert_eq!(req[0], 2); // Version
        assert_eq!(req[1], 1); // R=0 | Opcode=1
        assert_eq!(&req[4..8], &3600u32.to_be_bytes()); // Lifetime
        // 客户 IP 是 IPv4-mapped：前 80 位 0、次 16 位全 1、后 32 位地址
        assert_eq!(&req[8..18], &[0u8; 10]);
        assert_eq!(req[18], 0xFF);
        assert_eq!(req[19], 0xFF);
        assert_eq!(&req[20..24], &[192, 168, 1, 50]);
        assert_eq!(&req[24..36], &nonce);
        assert_eq!(req[36], 17); // Protocol UDP
        assert_eq!(&req[40..42], &4433u16.to_be_bytes()); // Internal Port
        assert_eq!(&req[42..44], &4433u16.to_be_bytes()); // Suggested External Port
        assert_eq!(&req[44..60], &[0u8; 16]); // Suggested External IP = 0
    }

    #[test]
    fn pcp_parses_map_response() {
        let nonce = [9u8; 12];
        let good = pcp_test_response(&nonce);
        assert_eq!(
            pcp_parse_map(&good, &nonce),
            Some((Ipv4Addr::new(1, 2, 3, 4), 4433))
        );
        // 版本不对（比如 NAT-PMP 的回答）
        let mut v = good;
        v[0] = 0;
        assert_eq!(pcp_parse_map(&v, &nonce), None);
        // R=0（那是请求，不是回答）
        let mut r = good;
        r[1] = 0x01;
        assert_eq!(pcp_parse_map(&r, &nonce), None);
        // opcode 不对（PEER）
        let mut o = good;
        o[1] = 0x82;
        assert_eq!(pcp_parse_map(&o, &nonce), None);
        // 结果码非 0
        let mut res = good;
        res[3] = 1;
        assert_eq!(pcp_parse_map(&res, &nonce), None);
        // nonce 对不上
        assert_eq!(pcp_parse_map(&good, &[8u8; 12]), None);
        // 太短
        assert_eq!(pcp_parse_map(&good[..40], &nonce), None);
        // 分到的不是 IPv4（比如 IPv6）
        let mut v6 = good;
        v6[54] = 0x00;
        v6[55] = 0x00;
        assert_eq!(pcp_parse_map(&v6, &nonce), None);
    }

    #[test]
    fn parse_http_url_variants() {
        assert_eq!(
            parse_http_url("http://192.168.1.1:5000/rootDesc.xml").unwrap(),
            ("192.168.1.1".into(), 5000, "/rootDesc.xml".into())
        );
        assert_eq!(
            parse_http_url("http://192.168.1.1/d.xml").unwrap(),
            ("192.168.1.1".into(), 80, "/d.xml".into())
        );
        assert_eq!(parse_http_url("ftp://x/"), None);
    }

    #[test]
    fn resolve_control_relative_and_absolute() {
        assert_eq!(
            resolve_control("http://192.168.1.1:5000/d.xml", "/ctl/IPConn").unwrap(),
            ("192.168.1.1".into(), 5000, "/ctl/IPConn".into())
        );
        assert_eq!(
            resolve_control("http://192.168.1.1:5000/d.xml", "ctl/IPConn").unwrap(),
            ("192.168.1.1".into(), 5000, "/ctl/IPConn".into())
        );
        assert_eq!(
            resolve_control("http://192.168.1.1:5000/d.xml", "http://10.0.0.1/x").unwrap(),
            ("10.0.0.1".into(), 80, "/x".into())
        );
    }

    #[test]
    fn find_wan_service_picks_the_right_block() {
        let xml = r#"<?xml version="1.0"?>
<root>
  <service>
    <serviceType>urn:schemas-upnp-org:service:WANDevice:1</serviceType>
    <controlURL>/ctl/WANDevice</controlURL>
  </service>
  <service>
    <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
    <serviceId>urn:upnp-org:serviceId:WANIPConn1</serviceId>
    <controlURL>/ctl/IPConn</controlURL>
  </service>
</root>"#;
        let (st, control) = find_wan_service(xml).unwrap();
        assert_eq!(st, "urn:schemas-upnp-org:service:WANIPConnection:1");
        assert_eq!(control, "/ctl/IPConn");
    }

    #[test]
    fn soap_ok_handles_success_conflict_and_fault() {
        assert!(soap_ok(204, ""));
        assert!(soap_ok(200, ""));
        // 718 = 映射已存在，算成功
        assert!(soap_ok(
            500,
            "<u:Error><errorCode>718</errorCode></u:Error>"
        ));
        // 其它错误码不算成功
        assert!(!soap_ok(
            500,
            "<u:Error><errorCode>501</errorCode></u:Error>"
        ));
        assert!(!soap_ok(500, "internal error"));
    }

    #[test]
    fn get_external_ip_extracted() {
        let body = "<s:Envelope><s:Body><u:GetExternalIPResponse><NewExternalIP>1.2.3.4</NewExternalIP></u:GetExternalIPResponse></s:Body></s:Envelope>";
        assert_eq!(
            tag_value(body, "NewExternalIP").unwrap(),
            "1.2.3.4"
        );
    }
}