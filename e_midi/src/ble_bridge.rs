//! Loopback access to an existing native BLE link. Remote clock traffic stays BLE.
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, OnceLock, Weak,
    },
    time::Duration,
};
use tungstenite::{
    accept_hdr_with_config,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::WebSocketConfig,
    Message,
};

pub const DISCOVERY_PORTS: std::ops::RangeInclusive<u16> = 17631..=17635;
static LINKS: OnceLock<Mutex<Vec<Weak<State>>>> = OnceLock::new();
static DISCOVERY: OnceLock<Result<(), String>> = OnceLock::new();
type BridgePeer = (usize, mpsc::SyncSender<Vec<u8>>);
struct State {
    name: String,
    id: String,
    path: String,
    port: u16,
    native_channel: u32,
    origins: Vec<String>,
    closed: AtomicBool,
    clients: AtomicUsize,
    peers: Mutex<HashMap<u32, BridgePeer>>,
    writes: mpsc::SyncSender<BleWrite>,
}
/// One write to the physical BLE link. Acknowledge after the platform write completes.
pub struct BleWrite {
    pub bytes: Vec<u8>,
    ack: Option<mpsc::SyncSender<Result<(), String>>>,
}
impl BleWrite {
    pub fn complete(self, result: Result<(), String>) {
        if let Some(ack) = self.ack {
            let _ = ack.try_send(result);
        }
    }
}
pub struct BleBridge {
    state: Arc<State>,
    writes: mpsc::Receiver<BleWrite>,
}
impl BleBridge {
    pub fn start(
        name: String,
        native_channel: u32,
        trusted_origins: &[&str],
    ) -> anyhow::Result<Self> {
        DISCOVERY
            .get_or_init(start_discovery)
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.clone()))?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let mut token = [0u8; 32];
        getrandom::fill(&mut token).map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let secret = token.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (tx, writes) = mpsc::sync_channel(128);
        let state = Arc::new(State {
            name,
            id: format!("desktop-ble-{port}"),
            path: format!("/ble/{secret}"),
            port,
            native_channel,
            origins: trusted_origins.iter().map(|s| s.to_string()).collect(),
            closed: AtomicBool::new(false),
            clients: AtomicUsize::new(0),
            peers: Mutex::new(HashMap::new()),
            writes: tx,
        });
        LINKS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .push(Arc::downgrade(&state));
        let weak = Arc::downgrade(&state);
        std::thread::spawn(move || {
            let mut serial = 0usize;
            loop {
                let Some(state) = weak.upgrade() else { break };
                if state.closed.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        if state.clients.load(Ordering::Relaxed) >= 64 {
                            continue;
                        }
                        state.clients.fetch_add(1, Ordering::Relaxed);
                        serial = serial.wrapping_add(1);
                        let owner = serial;
                        std::thread::spawn(move || {
                            serve_peer(stream, &state, owner);
                            state.clients.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { state, writes })
    }
    pub fn clients(&self) -> usize {
        self.state.clients.load(Ordering::Relaxed)
    }
    pub fn try_write(&self) -> Option<BleWrite> {
        self.writes.try_recv().ok()
    }
    pub fn notification(&self, bytes: &[u8]) {
        if let Some(channel) = channel(bytes) {
            let mut peers = self.state.peers.lock().unwrap();
            if let Some((_, tx)) = peers.get(&channel) {
                if tx.try_send(bytes.to_vec()).is_err() {
                    // A lost fragment would corrupt subsequent JSON. Remove only
                    // this slow client and close its remote channel instead.
                    peers.remove(&channel);
                    let mut bytes = vec![8];
                    bytes.extend(channel.to_le_bytes());
                    let _ = self.state.writes.try_send(BleWrite { bytes, ack: None });
                }
            }
        }
    }
}
impl Drop for BleBridge {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::Relaxed);
    }
}
fn channel(bytes: &[u8]) -> Option<u32> {
    (bytes.len() >= 5).then(|| u32::from_le_bytes(bytes[1..5].try_into().unwrap()))
}
fn valid_frame(bytes: &[u8]) -> bool {
    match bytes.first() {
        Some(4) => (5..=180).contains(&bytes.len()),
        Some(5) => bytes.len() == 7,
        Some(7 | 8) => bytes.len() == 5,
        _ => false,
    }
}
fn local_host(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}
fn allowed_origin(origin: &str, origins: &[String]) -> bool {
    origins.iter().any(|allowed| allowed == origin)
        || ["http://", "https://"].iter().any(|scheme| {
            let Some(authority) = origin.strip_prefix(scheme) else {
                return false;
            };
            ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
                authority == *host
                    || authority
                        .strip_prefix(host)
                        .and_then(|suffix| suffix.strip_prefix(':'))
                        .is_some_and(|port| port.parse::<u16>().is_ok())
            })
        })
}
fn reject() -> ErrorResponse {
    tungstenite::http::Response::builder()
        .status(403)
        .body(Some("BLE bridge request denied".into()))
        .unwrap()
}
#[derive(serde::Deserialize)]
struct WriteFrame {
    id: u32,
    bytes: Vec<u8>,
}
fn serve_peer(mut stream: TcpStream, state: &Arc<State>, owner: usize) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let accepted = accept_hdr_with_config(
        &mut stream,
        |request: &Request, response: Response| {
            let origin = request
                .headers()
                .get("Origin")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let host = request
                .headers()
                .get("Host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if request.uri().path() != state.path
                || !local_host(host, state.port)
                || !allowed_origin(origin, &state.origins)
            {
                return Err(reject());
            }
            Ok(response)
        },
        Some(
            WebSocketConfig::default()
                .max_message_size(Some(4096))
                .max_frame_size(Some(4096)),
        ),
    );
    let Ok(mut socket) = accepted else { return };
    let _ = socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(5)));
    let _ = socket
        .get_mut()
        .set_write_timeout(Some(Duration::from_millis(100)));
    let (notify, notifications) = mpsc::sync_channel(128);
    let mut owned = None;
    let mut pending: Option<(u32, mpsc::Receiver<Result<(), String>>)> = None;
    while !state.closed.load(Ordering::Relaxed) {
        if owned.is_some_and(|id| !state.peers.lock().unwrap().contains_key(&id)) {
            break;
        }
        for frame in notifications.try_iter().take(32) {
            if socket
                .send(Message::Text(
                    serde_json::json!({"frame":frame}).to_string().into(),
                ))
                .is_err()
            {
                return_cleanup(state, owner, owned);
                return;
            }
        }
        if let Some((id, ref ack)) = pending {
            match ack.try_recv() {
                Ok(result) => {
                    let value = match result {
                        Ok(()) => serde_json::json!({"ack":id,"ok":true}),
                        Err(error) => serde_json::json!({"ack":id,"ok":false,"error":error}),
                    };
                    if socket
                        .send(Message::Text(value.to_string().into()))
                        .is_err()
                    {
                        break;
                    }
                    pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if text.len() > 2048 || pending.is_some() {
                    break;
                }
                let Ok(write) = serde_json::from_str::<WriteFrame>(&text) else {
                    break;
                };
                if !valid_frame(&write.bytes) {
                    break;
                }
                let id = channel(&write.bytes).unwrap();
                if owned.is_none() {
                    if write.bytes[0] != 7 || id == state.native_channel {
                        break;
                    }
                    let mut peers = state.peers.lock().unwrap();
                    if peers.contains_key(&id) || peers.len() >= 64 {
                        break;
                    }
                    peers.insert(id, (owner, notify.clone()));
                    owned = Some(id);
                }
                if owned != Some(id) {
                    break;
                }
                let (tx, rx) = mpsc::sync_channel(1);
                if state
                    .writes
                    .try_send(BleWrite {
                        bytes: write.bytes,
                        ack: Some(tx),
                    })
                    .is_err()
                {
                    break;
                }
                pending = Some((write.id, rx));
            }
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            _ => break,
        }
    }
    let _ = socket.close(None);
    return_cleanup(state, owner, owned);
}
fn return_cleanup(state: &State, owner: usize, owned: Option<u32>) {
    if let Some(id) = owned {
        let mut peers = state.peers.lock().unwrap();
        if peers.get(&id).is_some_and(|(who, _)| *who == owner) {
            peers.remove(&id);
            let mut bytes = vec![8];
            bytes.extend(id.to_le_bytes());
            let _ = state.writes.try_send(BleWrite { bytes, ack: None });
        }
    }
}
fn start_discovery() -> Result<(), String> {
    let listener = DISCOVERY_PORTS
        .filter_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .next()
        .ok_or("No loopback BLE discovery port is available")?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            discovery_response(stream);
        }
    });
    Ok(())
}
fn discovery_response(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let port = stream.local_addr().map(|a| a.port()).unwrap_or(0);
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    while request.len() < 8192 && !request.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(n) => request.extend_from_slice(&buffer[..n]),
        }
    }
    let Ok(text) = std::str::from_utf8(&request) else {
        return;
    };
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let headers: HashMap<_, _> = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(k, v)| (k.to_ascii_lowercase(), v.trim()))
        })
        .collect();
    let origin = headers.get("origin").copied();
    let host = headers.get("host").copied().unwrap_or("");
    let mut links = LINKS.get_or_init(Default::default).lock().unwrap();
    links.retain(|link| link.strong_count() > 0);
    if !local_host(host, port)
        || origin.is_some_and(|origin| {
            !allowed_origin(origin, &[])
                && !links
                    .iter()
                    .filter_map(Weak::upgrade)
                    .any(|s| allowed_origin(origin, &s.origins))
        })
        || !(first == "GET /e-midi/ble/v1 HTTP/1.1" || first == "OPTIONS /e-midi/ble/v1 HTTP/1.1")
    {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let devices=links.iter().filter_map(Weak::upgrade).filter(|s|!s.closed.load(Ordering::Relaxed)&&origin.is_none_or(|origin|allowed_origin(origin,&s.origins))).map(|s|serde_json::json!({"id":s.id,"name":s.name,"endpoint":format!("ws://127.0.0.1:{}{}",s.port,s.path)})).collect::<Vec<_>>();
    let body = serde_json::json!({"protocol":"e-midi-ble-bridge-v1","devices":devices}).to_string();
    let cors = origin
        .map(|origin| format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"))
        .unwrap_or_default();
    let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\nAccess-Control-Allow-Private-Network: true\r\n{cors}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    let _ = stream.write_all(response.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::{client::IntoClientRequest, WebSocket};
    fn frame(kind: u8, id: u32) -> Vec<u8> {
        let mut frame = vec![kind];
        frame.extend(id.to_le_bytes());
        frame
    }
    fn request(bridge: &BleBridge, origin: &str) -> tungstenite::http::Request<()> {
        let mut request = format!("ws://127.0.0.1:{}{}", bridge.state.port, bridge.state.path)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Origin", origin.parse().unwrap());
        request
    }
    fn connect(bridge: &BleBridge) -> WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>> {
        let (mut socket, _) =
            tungstenite::connect(request(bridge, "http://localhost:54321")).unwrap();
        if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
        }
        socket
    }
    fn wire(bridge: &BleBridge, kind: u8, id: u32) {
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(write) = bridge.try_write() {
                assert_eq!(write.bytes[0], kind);
                assert_eq!(channel(&write.bytes), Some(id));
                write.complete(Ok(()));
                return;
            }
            assert!(
                std::time::Instant::now() < until,
                "Missing native BLE write"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn send(
        socket: &mut WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
        id: u32,
        bytes: Vec<u8>,
    ) {
        socket
            .send(Message::Text(
                serde_json::json!({"id":id,"bytes":bytes})
                    .to_string()
                    .into(),
            ))
            .unwrap();
    }
    #[test]
    fn notification_overflow_disconnects_only_the_slow_channel() {
        let bridge = BleBridge::start("Overflow test".into(), 99, &[]).unwrap();
        let (tx, _rx) = mpsc::sync_channel(1);
        bridge.state.peers.lock().unwrap().insert(11, (1, tx));
        bridge.notification(&frame(4, 11));
        bridge.notification(&frame(4, 11));
        assert!(!bridge.state.peers.lock().unwrap().contains_key(&11));
        wire(&bridge, 8, 11);
    }
    #[test]
    fn bridge_isolates_clients_and_closing_one_preserves_the_other() {
        let bridge = BleBridge::start("Test BLE host".into(), 99, &[]).unwrap();
        let mut a = connect(&bridge);
        let mut b = connect(&bridge);
        send(&mut a, 1, frame(7, 11));
        wire(&bridge, 7, 11);
        assert!(a
            .read()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("\"ok\":true"));
        send(&mut b, 1, frame(7, 22));
        wire(&bridge, 7, 22);
        b.read().unwrap();
        let data = frame(4, 22);
        bridge.notification(&data);
        let packet: serde_json::Value =
            serde_json::from_str(&b.read().unwrap().into_text().unwrap()).unwrap();
        assert_eq!(packet["frame"], serde_json::json!(data));
        a.close(None).unwrap();
        wire(&bridge, 8, 11);
        let mut probe = frame(5, 22);
        probe.extend(1u16.to_le_bytes());
        send(&mut b, 2, probe);
        wire(&bridge, 5, 22);
        assert!(b
            .read()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("\"ok\":true"));
        send(&mut b, 3, frame(7, 11));
        let _ = b.read();
        wire(&bridge, 8, 22);
    }
    #[test]
    fn default_bridge_origins_are_loopback_only() {
        for origin in [
            "http://localhost:8080",
            "https://localhost",
            "http://127.0.0.1",
            "http://[::1]:8080",
        ] {
            assert!(allowed_origin(origin, &[]));
        }
        for origin in [
            "https://example.com",
            "https://localhost.example",
            "http://127.0.0.1:8080@example.org",
            "null",
        ] {
            assert!(!allowed_origin(origin, &[]));
        }
    }
    #[test]
    fn bridge_rejects_untrusted_origins_tokens_and_hosts() {
        let bridge =
            BleBridge::start("Test BLE host".into(), 99, &["https://music.example"]).unwrap();
        assert!(tungstenite::connect(request(&bridge, "https://untrusted.example")).is_err());
        let mut bad = request(&bridge, "http://localhost:54321");
        *bad.uri_mut() = format!("ws://127.0.0.1:{}/ble/wrong", bridge.state.port)
            .parse()
            .unwrap();
        assert!(tungstenite::connect(bad).is_err());
        let mut bad = request(&bridge, "http://localhost:54321");
        bad.headers_mut()
            .insert("Host", "untrusted.example".parse().unwrap());
        assert!(tungstenite::connect(bad).is_err());
        assert!(bridge.try_write().is_none());
    }
    #[test]
    fn discovery_does_not_expose_tokens_to_another_origin() {
        let bridge =
            BleBridge::start("Discovery test".into(), 99, &["https://music.example"]).unwrap();
        for (origin, expected) in [
            ("https://untrusted.example", "403 Forbidden"),
            ("https://music.example", "200 OK"),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let server =
                std::thread::spawn(move || discovery_response(listener.accept().unwrap().0));
            let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                socket,
                "GET /e-midi/ble/v1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            server.join().unwrap();
            assert!(response.contains(expected));
            if expected.starts_with("403") {
                assert!(!response.contains(&bridge.state.path));
            } else {
                assert!(response.contains(&bridge.state.path));
            }
        }
    }
}
