//! 文件传输的通道：两台设备之间**自己的一条 QUIC 连接**，不再经账号服务转发字节。
//!
//! 为什么换掉原来那条（账号服务的 WebSocket，见 `server/auth` 的 `fs-*`）：
//!
//! * 原来每一块都要 `base64` + `serde_json` 解析一遍，几兆的块在 Python 那边是纯 CPU 开销；
//! * 账号服务是单个 asyncio 进程，还要顺带管登录、扫码、在线状态，文件字节和这些抢同一个事件循环；
//! * 一问一答，块大小受单帧上限限制。
//!
//! 现在：文件字节走 QUIC——二进制、有拥塞控制、原生多路复用（**一个请求一条流**，天然并行，
//! 不存在队头阻塞）。同一内网时直接连对方的局域网地址，不经过任何服务器；
//! 连不上（不在同一个内网、对面防火墙没放行）时由调用方退回原来那条隧道。
//!
//! # 帧格式
//!
//! 一条流上只跑一问一答，所以帧很简单：
//!
//! ```text
//! [u32 负载长度][u32 请求号][u8 操作][负载]
//! ```
//!
//! 负载里**只有小的是 JSON**（列目录、打开文件这种带路径和参数的），
//! 文件内容是**原始字节**——原来 base64 要凭空多出三分之一，还要两边各编解码一次。
//!
//! # 认证
//!
//! 和会话直连一样（见 [`crate::direct`]）：两端各有一张临时生成的自签名证书，
//! 指纹在加密的通道上交换（这里走账号服务那条隧道），TLS 握手时互相只认那张证书。
//! 握手完成时就知道对面是谁，中间人冒充不了任何一边。

use anyhow::{Context, Result, bail};
use quinn::{Connection, Endpoint, EndpointConfig, TransportConfig, VarInt};
use std::net::{Ipv6Addr, SocketAddr};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::direct::tls::{self, Cert};

/// 文件连接的传输参数。
///
/// 不能直接用会话直连那一套（[`crate::direct`] 的 `tls::transport`）：那边每条通道是**一条单向流**，
/// 所以 `max_concurrent_bidi_streams` 开的是 0——文件传输要的是"一个请求一条双向流"，
/// 沿用那边的参数时 `open_bi()` 会永远阻塞（对端根本不收双向流）。
/// 其余参数（BBR、大窗口、1 秒保活）照用。
fn transport() -> Arc<TransportConfig> {
    let mut t = tls::transport();
    t.max_concurrent_bidi_streams(VarInt::from_u32(64));
    Arc::new(t)
}

/// `[u8]` 的切片转成定长数组（帧头里那几个字段）
use std::convert::TryInto;

/// 列目录（负载：JSON `{"path": "..."}`；回答：JSON）
pub const OP_LIST: u8 = 1;
/// 打开一个文件（负载：JSON `{"path": "...", "write": false}`；回答：JSON `{"size": n}`）
pub const OP_OPEN: u8 = 2;
/// 读一段（负载：`[u32 id][u64 offset][u32 len]`；回答：`[u8 0][u8 eof][原始字节]`）
pub const OP_READ: u8 = 3;
/// 写一段（负载：`[u32 id][u64 offset][原始字节]`；回答：`[u8 0]`）
pub const OP_WRITE: u8 = 4;
/// 关掉打开着的文件（负载：`[u32 id]`；回答：`[u8 0]`）
pub const OP_CLOSE: u8 = 5;
/// 本机有哪些地方可以直接跳（桌面、下载……；负载：空；回答：JSON）
pub const OP_ROOTS: u8 = 6;
/// 这个路径在不在（负载：JSON `{"path": "..."}`；回答：JSON `true` / `false`）
pub const OP_EXISTS: u8 = 7;

/// 回答的第一个字节：后面跟的是正常结果
pub const OK: u8 = 0;
/// 回答的第一个字节：后面跟的是一句 UTF-8 错误说明
///
/// 读写那两个操作的结果是裸字节，没法像 JSON 那样拿一个字段表示失败，
/// 所以用首字节分开：不会和正常结果混起来
pub const ERR: u8 = 1;

/// 一帧
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// 请求号：一一对应地回到发起方，用来并发
    pub req: u32,
    /// [`OP_LIST`] 等
    pub op: u8,
    /// 负载（可能是 JSON，也可能是文件内容的原始字节）
    pub payload: Vec<u8>,
}

impl Frame {
    /// 负载是 JSON 的那些操作
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.payload).context("malformed frame payload")
    }

    /// 构造一帧 JSON 负载的
    pub fn value(op: u8, req: u32, value: serde_json::Value) -> Self {
        Self {
            req,
            op,
            payload: serde_json::to_vec(&value).unwrap_or_default(),
        }
    }
}

/// 一帧最多这么大：请求和回答都在一条流上，回答里最大的一块是一个读请求要的数据
/// （客户端按 2 MB 切，见 client/src/lib/files.ts 的 MAX_CHUNK），留出 JSON 和头的余量
pub const MAX_FRAME: usize = 8 << 20;

// ───────────────── 连接 ─────────────────

/// 开一条专给文件传输用的 QUIC 端点，返回它和它绑到的地址。
///
/// **不复用连中转的那个 socket**：那个 socket 上的连接是按会话 / 会话直连路由的，
/// 文件连接混进去就要在那边再分一路。自己绑一个端口（双栈、收发缓冲区调大了，同 [`crate::udp`]），
/// 把地址和证书指纹告诉对面就行——同一内网时这就是直连，不经过任何务器。
pub fn listen(cert: &Cert) -> Result<(Endpoint, SocketAddr)> {
    let (socket, _punch, runtime) = crate::direct::bind((Ipv6Addr::UNSPECIFIED, 0).into())
        .context("can't create a UDP socket for file transfers")?;
    let endpoint = Endpoint::new_with_abstract_socket(EndpointConfig::default(), None, socket, runtime)
        .context("can't create the file transfer endpoint")?;
    // 接受对面的连接时要求它出示证书，是谁握手之后按指纹认（见 accept）
    let mut server = tls::server_config(cert)?;
    server.transport_config(transport());
    endpoint.set_server_config(Some(server));
    let addr = endpoint.local_addr()?;
    Ok((endpoint, addr))
}

/// 本端的候选地址（端口都是文件端口的）：往公网去时用的 IPv4 / IPv6。
/// 多网卡时可能有一个以上的地址，都给对面，它挨个试
pub fn candidates(endpoint: &Endpoint) -> Vec<SocketAddr> {
    let Ok(local) = endpoint.local_addr() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for to in [crate::direct::PUBLIC_V4, crate::direct::PUBLIC_V6] {
        if to.is_ipv6() && local.is_ipv4() {
            continue;
        }
        if let Some(ip) = crate::direct::route_ip(to) {
            let a = SocketAddr::new(ip, local.port());
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

/// 接受一条文件连接，只认指纹是 `want` 的那台（其它证书的一律拒掉）
pub async fn accept(endpoint: &Endpoint, want: [u8; 32]) -> Result<Connection> {
    loop {
        let Some(incoming) = endpoint.accept().await else {
            bail!("the file transfer endpoint is closed");
        };
        let conn = incoming.await.context("a file connection failed the handshake")?;
        if tls::peer_fingerprint(&conn) == Some(want) {
            return Ok(conn);
        }
        tracing::debug!("refused a file connection from a peer this device didn't ask for");
    }
}

/// 连过去：本端证书 `cert`，只认对面指纹是 `peer` 的那台
pub async fn connect(
    endpoint: &Endpoint,
    cert: &Cert,
    peer: [u8; 32],
    addr: SocketAddr,
) -> Result<Connection> {
    let mut config = tls::client_config(cert, peer)?;
    config.transport_config(transport());
    let conn = endpoint
        .connect_with(config, addr, tls::SERVER_NAME)?
        .await
        .with_context(|| format!("can't reach the peer at {addr}"))?;
    Ok(conn)
}

/// 编码：`[u32 长度][u32 请求号][u8 操作][负载]`
pub fn encode(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + frame.payload.len());
    out.extend_from_slice(&(frame.payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&frame.req.to_be_bytes());
    out.push(frame.op);
    out.extend_from_slice(&frame.payload);
    out
}

/// 解码一帧（从流的开头读）。太大、读断了都报错
pub async fn decode<R: AsyncReadExt + Unpin>(r: &mut R) -> Result<Frame> {
    let mut head = [0u8; 9];
    r.read_exact(&mut head).await?;
    let len = u32::from_be_bytes(head[0..4].try_into()?) as usize;
    if len > MAX_FRAME {
        bail!("frame too large: {len} bytes");
    }
    let req = u32::from_be_bytes(head[4..8].try_into()?);
    let op = head[8];
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok(Frame { req, op, payload })
}

/// 发起方：发一个请求、等回答。**每个请求开一条新的双向流**，所以多个请求天然并行
pub async fn request(conn: &Connection, req: u32, op: u8, payload: Vec<u8>) -> Result<Frame> {
    let (mut send, mut recv) = conn.open_bi().await.context("can't open a stream")?;
    send.write_all(&encode(&Frame {
        req,
        op,
        payload,
    }))
    .await
    .context("can't write the request")?;
    send.finish().context("can't finish the request stream")?;
    let frame = decode(&mut recv).await?;
    if frame.req != req {
        bail!("the peer answered request {} with {}", req, frame.req);
    }
    Ok(frame)
}

/// 应答方：一条流一个请求，交给 `handle` 干活（**同步**的，磁盘 IO 由调用方放到阻塞线程池里），
/// 回答写回同一条流。连接关掉就返回
///
/// `handle` 会被多条流并发调用，所以要能 `Clone`（里面通常是 `Arc`）
pub async fn serve(
    conn: Connection,
    handle: impl Fn(Frame) -> Frame + Clone + Send + Sync + 'static,
) -> Result<()> {
    loop {
        let streams = tokio::select! {
            c = conn.closed() => {
                let _ = c;
                return Ok(());
            }
            i = conn.accept_bi() => match i {
                Ok(s) => s,
                Err(_) => return Ok(()),
            },
        };
        let handle = handle.clone();
        tokio::spawn(async move {
            let (mut send, mut recv) = streams;
            let frame = match decode(&mut recv).await {
                Ok(f) => f,
                Err(_) => return,
            };
            let reply = handle(frame);
            let _ = send.write_all(&encode(&reply)).await;
            let _ = send.shutdown().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn round_trips() {
        for (op, payload) in [
            (OP_LIST, br#"{"path":"D:\\"}"#.to_vec()),
            (OP_READ, vec![0xABu8; 1 << 20]),
            (OP_ROOTS, Vec::new()),
        ] {
            let frame = Frame {
                req: 7,
                op,
                payload: payload.clone(),
            };
            let bytes = encode(&frame);
            assert_eq!(&bytes[0..4], &(payload.len() as u32).to_be_bytes());
            assert_eq!(bytes.len(), 9 + payload.len());
            let mut cursor = &bytes[..];
            let back = decode(&mut cursor).await.unwrap();
            assert_eq!(back, frame);
        }
    }

    #[tokio::test]
    async fn oversized_frame_is_refused() {
        // 长度字段说 9 MB，实际一个字节也不发：应该在读负载之前就拒掉
        let mut bytes = vec![0u8; 9];
        bytes[0..4].copy_from_slice(&((9 << 20) as u32).to_be_bytes());
        let mut cursor = &bytes[..];
        let err = decode(&mut cursor).await.unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
    }

    #[tokio::test]
    async fn json_payloads() {
        let frame = Frame::value(OP_LIST, 3, serde_json::json!({"path": "C:/"}));
        let mut cursor = &encode(&frame)[..];
        let back = decode(&mut cursor).await.unwrap();
        assert_eq!(back.json().unwrap()["path"], "C:/");
        assert_eq!(back.req, 3);
        assert_eq!(back.op, OP_LIST);
    }

    /// 本机回环上跑一遍**真的 QUIC**：两端各自一张证书、互相只认对方的指纹，
    /// 发起方并发发三个请求（每个请求一条流），回答按请求号对上
    #[tokio::test]
    async fn request_over_a_real_quic_connection() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        let server_cert = Cert::generate().unwrap();
        let client_cert = Cert::generate().unwrap();
        let (server_ep, bound) = listen(&server_cert).unwrap();
        // 绑的是 [::]:0 / 0.0.0.0:0，连的时候要换成同地址族的回环地址
        let addr = SocketAddr::new(
            match bound.ip() {
                IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
                IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            },
            bound.port(),
        );

        let serving = tokio::spawn(async move {
            let conn = accept(&server_ep, client_cert.fingerprint).await.unwrap();
            serve(conn, |f| Frame {
                req: f.req,
                op: f.op,
                payload: vec![f.op, 0xEE],
            })
            .await
            .unwrap();
        });

        let (client_ep, _) = listen(&client_cert).unwrap();
        // QUIC 自己不会超时（连不上就一直重传），所以这里卡一个：测东西不能挂在里面
        let conn = tokio::time::timeout(
            Duration::from_secs(10),
            connect(&client_ep, &client_cert, server_cert.fingerprint, addr),
        )
        .await
        .expect("connecting timed out")
        .expect("can't connect to the peer");

        let mut asked = Vec::new();
        for req in 1..=3u32 {
            let c = conn.clone();
            asked.push(tokio::spawn(async move {
                request(&c, req, OP_LIST, b"hi".to_vec()).await.unwrap()
            }));
        }
        for (i, task) in asked.into_iter().enumerate() {
            let frame = task.await.unwrap();
            assert_eq!(frame.req, i as u32 + 1, "回答要和请求号对上");
            assert_eq!(frame.op, OP_LIST);
            assert_eq!(frame.payload, vec![OP_LIST, 0xEE]);
        }

        // 指纹对不上的连不上：换一张证书当对面，握手阶段就拒了
        let stranger = Cert::generate().unwrap();
        let (other_ep, _) = listen(&stranger).unwrap();
        let err = tokio::time::timeout(
            Duration::from_secs(10),
            connect(&other_ep, &stranger, [0u8; 32], addr),
        )
        .await;
        match err {
            Ok(Ok(_)) => panic!("a peer with the wrong fingerprint must not be accepted"),
            // 超时（对面的包根本没回执）或者握手报错都算拒了
            Ok(Err(e)) => assert!(format!("{e:#}").contains("can't reach"), "{e:#}"),
            Err(_) => {}
        }

        drop(conn);
        serving.abort();
    }
}
