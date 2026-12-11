//! 端口转发：把本机的一个端口接到**对方电脑的 `127.0.0.1:端口`** 上。
//!
//! 走账号服务的 WebSocket 隧道（和文件传输同一套，见 [`crate::peer`]）：两台设备在同一个账号里、
//! 对方在线就能用，不需要正开着远程会话，也不需要配对码。代价和文件传输一样——控制码属于别的账号
//! 就用不了，界面上会说明。
//!
//! 一条规则 = 一条隧道 = 一个本机监听端口。隧道里的帧都是 JSON（服务端只转 `data`、不解析，
//! 所以协议怎么改都不用重新部署账号服务）：
//!
//! ```json
//! {"hi": "ports", "port": 3389}    发起方先说转哪个端口（应答方据此认领这条隧道）
//! {"c": 3}                         发起方接受了一条本机连接，请对方去拨号
//! {"c": 3, "ok": true}             对方拨通了（只是让界面数字好看一点，不影响数据）
//! {"c": 3, "x": true, "err": "…"}  对方拨不通（这句英文显示在规则上）
//! {"c": 3, "d": "<base64>"}        这一条连接上的一段数据（32 KB 一块）
//! {"c": 3, "eof": true}            这一条连接的这个方向写完了（半关，另一方向还能继续）
//! ```
//!
//! 为什么连端口也要 base64 塞进 JSON：换成二进制帧就要改服务端转发（现在它只认"原样转 data"），
//! 而 32 KB 一块带来的 +33% 开销换的是"以后改协议不用再让别人升级服务端"。
//!
//! 只监听 `127.0.0.1`、只连对方的 `127.0.0.1`：不把本机暴露到局域网，也不借对方电脑当跳板。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use nife_remote_link::Problem;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, watch};
use tracing::{debug, info, warn};

use crate::peer;

/// 规则列表变了（窗口听这个）
const EVENT: &str = "ports-changed";

/// 一次往隧道里发多少字节（base64 之后约 43 KB，远小于 WebSocket 的帧上限）
const CHUNK: usize = 32 * 1024;

/// 一条连接上排队等着写进本机 socket 的数据块数（对端发太快时用它顶住）
const QUEUE: usize = 64;

/// 列表脏了：下一次节流推送时发出去
static DIRTY: AtomicBool = AtomicBool::new(false);

/// 界面看到的一条规则
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleInfo {
    pub id: u32,
    /// 对方控制码
    pub code: String,
    /// 对方的设备名（还没连上时是窗口带过来的那个）
    pub name: String,
    /// 对方电脑上的端口
    pub remote: u16,
    /// 本机监听的端口（`local` 填 0 时是系统挑的，开始之后这里就是实际端口）
    pub local: u16,
    /// `idle`（没在转）/ `starting`（正在连对方）/ `listening` / `failed`
    pub state: String,
    /// 出问题时的技术信息（英文），界面翻成一句话
    pub error: String,
    /// 现在几条连接
    pub conns: u32,
    /// 发给对方 / 从对方收到的字节数（只算数据，不算协议开销）
    pub sent: u64,
    pub received: u64,
}

/// 一条隧道（两端各有一份）
struct Link {
    /// 本端是发起方（在监听）还是应答方（在拨号）
    initiator: bool,
    /// 对方电脑上的端口：发起方一开始就知道，应答方从 `hi` 帧里拿到（0 = 还不知道）
    remote: AtomicU32,
    /// 现在几条连接
    conns: AtomicU32,
    sent: AtomicU64,
    received: AtomicU64,
    /// 最近一次出事（对方拨不通、连接跟不上），空 = 没事
    error: Mutex<String>,
    /// 连接号 → 往本机 socket 写的通道（收到数据就塞进去）
    ids: Mutex<HashMap<u32, mpsc::Sender<In>>>,
}

/// 从隧道收到、要写进本机 socket 的东西
enum In {
    Data(Vec<u8>),
    /// 对端不再发了：写完剩下的就关掉写的这一半
    Eof,
    /// 直接断
    Abort,
}

struct Rule {
    info: RuleInfo,
    /// 正在转的时候的那一份；没在转就是 `None`
    run: Option<Run>,
}

struct Run {
    tid: u32,
    /// 让监听循环退出（停止、删除规则、隧道断了都用它）
    stop: Arc<Notify>,
}

struct Hub {
    rules: Vec<Rule>,
    next_id: u32,
    /// 隧道号 → 隧道
    links: HashMap<u32, Arc<Link>>,
}

fn hub() -> &'static Mutex<Hub> {
    static HUB: OnceLock<Mutex<Hub>> = OnceLock::new();
    HUB.get_or_init(|| {
        Mutex::new(Hub {
            rules: Vec::new(),
            next_id: 1,
            links: HashMap::new(),
        })
    })
}

/// 规则列表变了：下一次节流推送时一起发出去
fn touch() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// 装上界面通知：规则一变（状态、连接数、流量）就推一次，400 毫秒内最多一次
///
/// 流量数字一直在跳，每变一次就推等于让窗口每秒重画几十次。
pub fn install(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(400));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if DIRTY.swap(false, Ordering::Relaxed) {
                let _ = app.emit(EVENT, list());
            }
        }
    });
}

/// 界面上那几条规则（连接数、流量从正在跑的隧道里现取）
pub fn list() -> Vec<RuleInfo> {
    let h = hub().lock().unwrap();
    let mut out = Vec::with_capacity(h.rules.len());
    for rule in &h.rules {
        let mut info = rule.info.clone();
        if let Some(link) = rule.run.as_ref().and_then(|run| h.links.get(&run.tid)) {
            info.conns = link.conns.load(Ordering::Relaxed);
            info.sent = link.sent.load(Ordering::Relaxed);
            info.received = link.received.load(Ordering::Relaxed);
            // 对方拨不通：隧道还是好的（换个应用在听就好了），只把原因挂在旁边显示
            info.error = link.error.lock().unwrap().clone();
        }
        out.push(info);
    }
    out
}

/// 加一条规则并开始转发。`local` 为 0 时由系统挑一个空闲端口
pub fn add(code: &str, name: &str, remote: u16, local: u16) -> Result<RuleInfo, Problem> {
    let info = {
        let mut h = hub().lock().unwrap();
        let id = h.next_id;
        h.next_id += 1;
        let info = RuleInfo {
            id,
            code: code.to_owned(),
            name: name.to_owned(),
            remote,
            local,
            state: "starting".to_owned(),
            error: String::new(),
            conns: 0,
            sent: 0,
            received: 0,
        };
        h.rules.push(Rule {
            info: info.clone(),
            run: None,
        });
        info
    };
    tauri::async_runtime::spawn(async move {
        // 连不上就把原因写在规则上（规则留着，用户改一下再试）
        let _ = start_rule(info.id).await;
    });
    Ok(info)
}

/// 开始转发（连对方、开始监听）。已经在转的话什么都不做。
/// 失败时规则变成 `failed`，`error` 里是原因
pub async fn start_rule(id: u32) -> Result<(), String> {
    let (code, remote, local) = {
        let mut h = hub().lock().unwrap();
        let Some(rule) = h.rules.iter_mut().find(|r| r.info.id == id) else {
            return Err("no such rule".to_owned());
        };
        if rule.run.is_some() {
            return Ok(());
        }
        rule.info.state = "starting".to_owned();
        rule.info.error.clear();
        (rule.info.code.clone(), rule.info.remote, rule.info.local)
    };
    touch();

    // 1. 先连上对方：连不上就别占着本机端口
    let tid = match peer::open(&code, peer::Kind::Ports).await {
        Ok(tid) => tid,
        Err(e) => {
            set_failed(id, &e);
            return Err(e);
        }
    };
    let link = Arc::new(Link {
        initiator: true,
        remote: AtomicU32::from(u32::from(remote)),
        conns: AtomicU32::new(0),
        sent: AtomicU64::new(0),
        received: AtomicU64::new(0),
        error: Mutex::new(String::new()),
        ids: Mutex::new(HashMap::new()),
    });
    hub().lock().unwrap().links.insert(tid, link.clone());

    // 2. 告诉对方转哪个端口（应答方收到这一帧才认领这条隧道）
    if let Err(e) = peer::send_wait(tid, json!({"hi": "ports", "port": remote})).await {
        peer::close(tid);
        drop_link(tid);
        set_failed(id, &e);
        return Err(e);
    }

    // 3. 开始监听本机端口
    let listener = match TcpListener::bind(("127.0.0.1", local)).await {
        Ok(l) => l,
        Err(e) => {
            peer::close(tid);
            drop_link(tid);
            let text = format!("can't listen on 127.0.0.1:{local}: {e}");
            set_failed(id, &text);
            return Err(text);
        }
    };
    let actual = listener.local_addr().map(|a| a.port()).unwrap_or(local);
    let stop = Arc::new(Notify::new());
    {
        let mut h = hub().lock().unwrap();
        if let Some(rule) = h.rules.iter_mut().find(|r| r.info.id == id) {
            rule.info.local = actual;
            rule.info.state = "listening".to_owned();
            rule.info.error.clear();
            rule.run = Some(Run {
                tid,
                stop: stop.clone(),
            });
        }
    }
    info!(id, tid, actual, remote, "port forwarding started");
    touch();

    // 4. 接受本机连接：一条连接 = 隧道里的一个连接号
    let tasks = link.clone();
    tauri::async_runtime::spawn(async move {
        let mut next = 1u32;
        loop {
            let accepted = tokio::select! {
                _ = stop.notified() => break,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, _)) = accepted else {
                warn!(id, "can't accept a local connection");
                continue;
            };
            let cid = next;
            next += 1;
            let (tx, rx) = mpsc::channel::<In>(QUEUE);
            tasks.ids.lock().unwrap().insert(cid, tx);
            tasks.conns.fetch_add(1, Ordering::Relaxed);
            touch();
            let link = tasks.clone();
            tauri::async_runtime::spawn(async move {
                // 请对方拨号；数据不用等它回话（同一条隧道里有序，它先看到 `c` 再看到数据）
                if let Err(e) = peer::send_wait(tid, json!({"c": cid})).await {
                    debug!(tid, cid, "can't ask the peer to dial: {e}");
                }
                serve(stream, tid, cid, link, rx).await;
            });
        }
        // 停止：隧道关掉，对面那条规则跟着进入失败状态（它收到 `fs-gone`）
        peer::close(tid);
        drop_link(tid);
        info!(id, tid, "port forwarding stopped");
        touch();
    });
    Ok(())
}

/// 停止转发：关隧道、停监听。规则还在列表里，可以再开
pub fn stop(id: u32) {
    let stop = {
        let mut h = hub().lock().unwrap();
        let Some(rule) = h.rules.iter_mut().find(|r| r.info.id == id) else {
            return;
        };
        rule.info.state = "idle".to_owned();
        rule.info.error.clear();
        // 本机端口可能换过（`local` 填 0 时是系统挑的）：留着实际那个，
        // 下次开始还用同一个——用户已经把它记住了
        rule.run.take().map(|run| run.stop)
    };
    if let Some(stop) = stop {
        stop.notify_one();
    }
    touch();
}

/// 删掉一条规则（在转的话先停）
pub fn remove(id: u32) {
    stop(id);
    hub().lock().unwrap().rules.retain(|r| r.info.id != id);
    touch();
}

/// 账号服务的连接断了（重连、退出）：正在转的规则全部停掉
pub fn reset() {
    let stops: Vec<Arc<Notify>> = {
        let mut h = hub().lock().unwrap();
        for link in h.links.values() {
            link.ids.lock().unwrap().clear();
        }
        h.links.clear();
        h.rules
            .iter_mut()
            .filter_map(|rule| {
                let run = rule.run.take()?;
                rule.info.state = "failed".to_owned();
                rule.info.error = "the account connection is gone".to_owned();
                Some(run.stop)
            })
            .collect()
    };
    for stop in stops {
        stop.notify_one();
    }
    touch();
}

/// 隧道断了（对方掉线、对面停掉转发、账号连接重连）：停掉对应的规则
pub fn tunnel_gone(tid: u32) {
    let stops: Vec<Arc<Notify>> = {
        let mut h = hub().lock().unwrap();
        if let Some(link) = h.links.remove(&tid) {
            link.ids.lock().unwrap().clear();
        }
        h.rules
            .iter_mut()
            .filter(|rule| rule.run.as_ref().is_some_and(|run| run.tid == tid))
            .filter_map(|rule| {
                let run = rule.run.take()?;
                rule.info.state = "failed".to_owned();
                rule.info.error = "the other computer closed the connection".to_owned();
                Some(run.stop)
            })
            .collect()
    };
    if !stops.is_empty() {
        warn!(tid, "a port forwarding tunnel is gone");
    }
    for stop in stops {
        stop.notify_one();
    }
    touch();
}

/// 隧道里来了一帧。两端都从这里进（谁发起的看 [`Link::initiator`]）
pub fn on_data(tid: u32, data: &Value) {
    // 应答方：第一帧是招呼——这时候才知道对面要转哪个端口，隧道的状态也在这里建
    if data.get("hi").and_then(Value::as_str) == Some("ports") {
        let port = data.get("port").and_then(Value::as_u64).unwrap_or(0) as u32;
        let link = Arc::new(Link {
            initiator: false,
            remote: AtomicU32::new(port),
            conns: AtomicU32::new(0),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            error: Mutex::new(String::new()),
            ids: Mutex::new(HashMap::new()),
        });
        hub().lock().unwrap().links.insert(tid, link);
        debug!(tid, port, "serving port forwarding for another device");
        return;
    }

    let link = hub().lock().unwrap().links.get(&tid).cloned();
    let Some(link) = link else {
        return; // 隧道已经没了：丢掉
    };

    let cid = data.get("c").and_then(Value::as_u64).unwrap_or(0) as u32;
    if cid == 0 {
        return;
    }

    if let Some(d) = data.get("d").and_then(Value::as_str) {
        match base64::engine::general_purpose::STANDARD.decode(d.as_bytes()) {
            Ok(bytes) => {
                link.received.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                feed(&link, cid, In::Data(bytes));
                touch();
            }
            Err(e) => {
                warn!(tid, cid, "bad base64 in a port forwarding frame: {e}");
                feed(&link, cid, In::Abort);
            }
        }
        return;
    }
    if data.get("eof").and_then(Value::as_bool).unwrap_or(false) {
        feed(&link, cid, In::Eof);
        return;
    }
    if data.get("x").and_then(Value::as_bool).unwrap_or(false) {
        // 对方拨不通：记下原因给界面看
        if let Some(err) = data.get("err").and_then(Value::as_str) {
            *link.error.lock().unwrap() = err.to_owned();
            touch();
        }
        feed(&link, cid, In::Abort);
        return;
    }
    if data.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return; // 对方拨通了：不用做什么
    }
    // 剩下就是"请拨号"（只有发起方会发）
    if !link.initiator {
        dial(tid, cid, link);
    }
}

/// 把一块数据交给对应的本机 socket。队列满了就断掉这条连接：
/// 宁可让它重连，也不要静默丢字节（丢掉的话上层的协议就乱了）
fn feed(link: &Arc<Link>, cid: u32, item: In) {
    let Some(tx) = link.ids.lock().unwrap().get(&cid).cloned() else {
        return; // 这条连接已经收工了
    };
    if tx.try_send(item).is_err() {
        warn!(cid, "a port forwarding connection can't keep up; dropping it");
        *link.error.lock().unwrap() = "the connection is too slow".to_owned();
        link.ids.lock().unwrap().remove(&cid);
        touch();
    }
}

/// 应答方：去连自己这台电脑上的 `127.0.0.1:端口`，连上了就搬数据
fn dial(tid: u32, cid: u32, link: Arc<Link>) {
    let remote = link.remote.load(Ordering::Relaxed) as u16;
    if remote == 0 {
        // 招呼还没到就来了数据：不正常，直接断
        warn!(tid, cid, "a port forwarding connection came before the port was known");
        return;
    }
    let (tx, rx) = mpsc::channel::<In>(QUEUE);
    link.ids.lock().unwrap().insert(cid, tx);
    link.conns.fetch_add(1, Ordering::Relaxed);
    touch();
    tauri::async_runtime::spawn(async move {
        match TcpStream::connect(("127.0.0.1", remote)).await {
            Ok(stream) => {
                let _ = peer::send_wait(tid, json!({"c": cid, "ok": true})).await;
                serve(stream, tid, cid, link, rx).await;
            }
            Err(e) => {
                warn!(tid, cid, "can't reach 127.0.0.1:{remote}: {e}");
                let err = e.to_string();
                *link.error.lock().unwrap() = err.clone();
                link.conns.fetch_sub(1, Ordering::Relaxed);
                link.ids.lock().unwrap().remove(&cid);
                let _ = peer::send_wait(tid, json!({"c": cid, "x": true, "err": err})).await;
                touch();
            }
        }
    });
}

/// 一条连接的搬运工：本机 socket ↔ 隧道。两个方向各一只脚，半关（`eof`）时只关写的那一半
async fn serve(stream: TcpStream, tid: u32, cid: u32, link: Arc<Link>, rx: mpsc::Receiver<In>) {
    let (mut rd, mut wr) = stream.into_split();
    // 两个方向都结束了才收工（否则半关之后，另一方向的数据就送不出去了）
    let (local_end, local_watch) = watch::channel(false);
    let (peer_end, peer_watch) = watch::channel(false);
    let mut wait_peer = peer_watch.clone();
    let mut wait_local = local_watch.clone();
    // 对面拨不通 / 直接断开时，把还在等本机数据的那只脚拽出来
    let abort = Arc::new(Notify::new());

    let stop = abort.clone();
    let up = async {
        let mut buf = vec![0u8; CHUNK];
        loop {
            let read = tokio::select! {
                _ = stop.notified() => break,
                read = rd.read(&mut buf) => read,
            };
            match read {
                Ok(0) => {
                    let _ = peer::send_wait(tid, json!({"c": cid, "eof": true})).await;
                    break;
                }
                Ok(n) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(&buf[..n]);
                    if peer::send_wait(tid, json!({"c": cid, "d": data})).await.is_err() {
                        break;
                    }
                    link.sent.fetch_add(n as u64, Ordering::Relaxed);
                }
                Err(_) => {
                    let _ = peer::send_wait(tid, json!({"c": cid, "x": true})).await;
                    break;
                }
            }
        }
        let _ = local_end.send(true);
        // 本机说完了：等对面也说完（它可能还要回数据）
        let _ = wait_peer.wait_for(|done| *done).await;
    };

    let down = async {
        let mut rx = rx;
        while let Some(item) = rx.recv().await {
            match item {
                In::Data(bytes) => {
                    if wr.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                In::Eof => {
                    let _ = wr.shutdown().await;
                    let _ = peer_end.send(true);
                    // 对面写完了：等本机这边也读完（半关的语义）
                    let _ = wait_local.wait_for(|done| *done).await;
                    break;
                }
                In::Abort => {
                    let _ = wr.shutdown().await;
                    abort.notify_one();
                    break;
                }
            }
        }
    };

    tokio::join!(up, down);
    link.conns.fetch_sub(1, Ordering::Relaxed);
    link.ids.lock().unwrap().remove(&cid);
    touch();
}

/// 这条隧道的状态不要了（隧道已经关了、或者根本没建起来）。
///
/// 顺手清掉连接表：里面的发送通道一没，各条连接上的搬运任务就知道该收工了
/// （半关着的连接本来会一直等对面关——隧道都没了就别等了）。
fn drop_link(tid: u32) {
    if let Some(link) = hub().lock().unwrap().links.remove(&tid) {
        link.ids.lock().unwrap().clear();
    }
}

/// 规则进入失败状态（原因原样留着给界面翻）
fn set_failed(id: u32, error: &str) {
    warn!(id, "port forwarding rule {id} failed: {error}");
    if let Some(rule) = hub().lock().unwrap().rules.iter_mut().find(|r| r.info.id == id) {
        rule.info.state = "failed".to_owned();
        rule.info.error = error.to_owned();
    }
    touch();
}

#[cfg(test)]
mod tests {
    //! 端到端：一边假装是账号服务（`peer::connect` 给的通道 + 手动塞 `fs-*` 消息），
    //! 一边用真的 TCP 连接走一遍"本机端口 → 对方端口"的来回。
    //!
    //! 两个角色在同一个进程里跑，所以顺序来：先测应答方（对面拨号），再测发起方（自己监听）。

    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener as StdListener;

    /// 一个回显服务，充当"对方电脑端口上的那个程序"
    fn echo_server() -> u16 {
        let listener = StdListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut socket = stream;
                    let mut buf = [0u8; 4096];
                    loop {
                        match socket.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if socket.write_all(&buf[..n]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });
        port
    }

    fn b64(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    }

    /// 从通道里等下一条属于这条隧道的消息（前一个阶段收尾时的残帧会被跳过）
    fn next_frame(rx: &mut mpsc::Receiver<Value>, rt: &tokio::runtime::Runtime, tid: u32) -> Value {
        rt.block_on(async {
            loop {
                let value = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .expect("nothing came back from the tunnel")
                    .expect("the outgoing channel is closed");
                if value.get("id").and_then(Value::as_u64) == Some(u64::from(tid)) {
                    return value;
                }
            }
        })
    }

    /// 等下一条属于这条隧道的数据帧，返回里面的 `data`
    fn next_data(rx: &mut mpsc::Receiver<Value>, rt: &tokio::runtime::Runtime, tid: u32) -> Value {
        loop {
            let value = next_frame(rx, rt, tid);
            if value.get("type").and_then(Value::as_str) == Some("fs-send") {
                return value["data"].clone();
            }
        }
    }

    #[test]
    fn forwards_ports_both_ways() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let echo = echo_server();

        // ── 应答方：对面（另一台设备）要转它的 3389 ──
        let (out, mut rx) = mpsc::channel::<Value>(64);
        peer::connect(out, None);
        peer::handle(None, &json!({"type": "fs-call", "id": 7, "from": "111111"}));
        peer::handle(None, &json!({"type": "fs-data", "id": 7, "data": {"hi": "ports", "port": echo}}));
        peer::handle(None, &json!({"type": "fs-data", "id": 7, "data": {"c": 1}}));
        let reply = next_data(&mut rx, &rt, 7);
        assert_eq!(reply["c"], json!(1));
        assert_eq!(reply["ok"], json!(true), "the far side should be reachable");

        // 数据过去、回显回来
        peer::handle(None, &json!({"type": "fs-data", "id": 7, "data": {"c": 1, "d": b64("ping")}}));
        let reply = next_data(&mut rx, &rt, 7);
        assert_eq!(reply["c"], json!(1));
        assert_eq!(reply["d"], json!(b64("ping")), "the echo should come back");
        // 半关：对面说不再发了，这边不能报错
        peer::handle(None, &json!({"type": "fs-data", "id": 7, "data": {"c": 1, "eof": true}}));
        // 隧道断了：连接表要清空
        peer::handle(None, &json!({"type": "fs-gone", "id": 7, "reason": "closed"}));
        peer::disconnect();

        // ── 发起方：本机开一个端口，接到对方（这里用同一个回显服务）──
        let (out, mut rx) = mpsc::channel::<Value>(64);
        peer::connect(out, None);
        let rule = add("222222", "B", echo, 0).unwrap();
        // 等它发 `fs-open`
        let frame = rt.block_on(async {
            loop {
                let value = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .expect("no fs-open came out")
                    .unwrap();
                if value.get("type").and_then(Value::as_str) == Some("fs-open") {
                    return value;
                }
            }
        });
        let use_id = frame["use"].as_u64().unwrap();
        peer::handle(None, &json!({"type": "fs-opened", "use": use_id, "id": 9}));
        // 隧道通了之后先说转哪个端口
        let hi = next_data(&mut rx, &rt, 9);
        assert_eq!(hi["hi"], json!("ports"));
        assert_eq!(hi["port"], json!(echo));

        // 等监听起来，拿到系统挑的端口
        let local = wait_listening(rule.id);
        let mut client = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
        client.write_all(b"ping").unwrap();

        // 隧道里应该出现"请拨号"，然后是数据
        let frame = next_data(&mut rx, &rt, 9);
        let cid = frame["c"].as_u64().unwrap();
        let frame = next_data(&mut rx, &rt, 9);
        assert_eq!(frame["c"], json!(cid));
        assert_eq!(frame["d"], json!(b64("ping")));

        // 对方拨通了、并且回一段数据：本机这条连接应该收到
        peer::handle(None, &json!({"type": "fs-data", "id": 9, "data": {"c": cid, "ok": true}}));
        peer::handle(None, &json!({"type": "fs-data", "id": 9, "data": {"c": cid, "d": b64("pong")}}));
        let mut buf = [0u8; 4];
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"pong");

        stop(rule.id);
        peer::disconnect();
    }

    /// 等到规则变成"在监听"，返回本机端口
    fn wait_listening(id: u32) -> u16 {
        for _ in 0..100 {
            if let Some(rule) = list().into_iter().find(|r| r.id == id) {
                if rule.state == "listening" {
                    return rule.local;
                }
                assert!(rule.state != "failed", "the rule failed: {}", rule.error);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the rule never started listening");
    }
}
