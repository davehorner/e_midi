//! Bounded follower-only WebSocket adapter to the existing Zenoh session.
use crate::{network::TOPIC, session::Packet};
use std::{
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};
use tungstenite::{
    handshake::server::{ErrorResponse, Request, Response},
    protocol::WebSocketConfig,
    Message,
};
use zenoh::Wait;

fn origin_allowed(origin: &str) -> bool {
    if origin == "https://dave.thehorners.com" {
        return true;
    }
    let Some(authority) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let host = authority.split(':').next().unwrap_or_default();
    host == "localhost"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_private() || ip.is_loopback())
        || authority.starts_with("[::1]")
}
pub(crate) fn start(
    session: zenoh::Session,
    port: u16,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    let port = listener.local_addr()?.port();
    let endpoint = format!("ws://127.0.0.1:{port}/?token={token}");
    listener.set_nonblocking(true)?;
    let count = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if count.fetch_add(1, Ordering::Relaxed) >= 8 {
                        count.fetch_sub(1, Ordering::Relaxed);
                        continue;
                    }
                    let (session, stop, count, token) =
                        (session.clone(), stop.clone(), count.clone(), token.clone());
                    std::thread::spawn(move || {
                        if let Err(e) = client(stream, session, stop, &token) {
                            log::info!("e_midi browser disconnected: {e}");
                        }
                        count.fetch_sub(1, Ordering::Relaxed);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => {
                    log::warn!("e_midi browser listener: {e}");
                    break;
                }
            }
        }
    });
    Ok(endpoint)
}
fn client(
    stream: TcpStream,
    session: zenoh::Session,
    stop: Arc<AtomicBool>,
    token: &str,
) -> anyhow::Result<()> {
    // accept() inherits nonblocking mode on Windows. The listener must stay
    // nonblocking for shutdown, but each bounded client thread performs a
    // blocking, timeout-limited HTTP Upgrade handshake.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_millis(100)))?;
    stream.set_nodelay(true)?;
    let expected = format!("token={token}");
    let check = move |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let origin = req
            .headers()
            .get("origin")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let valid = req.uri().path() == "/"
            && req.uri().query() == Some(expected.as_str())
            && origin_allowed(origin);
        if valid {
            Ok(response)
        } else {
            Err(tungstenite::http::Response::builder()
                .status(403)
                .body(Some(
                    "Use the browser join link from the native viewer".into(),
                ))
                .unwrap())
        }
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(crate::session_codec::MAX_FRAME))
        .max_frame_size(Some(crate::session_codec::MAX_FRAME));
    let mut ws = tungstenite::accept_hdr_with_config(stream, check, Some(config))?;
    ws.get_mut()
        .set_read_timeout(Some(Duration::from_millis(10)))?;
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(32);
    let _subscriber = session
        .declare_subscriber(TOPIC)
        .callback(move |s| {
            if s.payload().len() <= crate::session_codec::MAX_FRAME {
                let _ = tx.try_send(s.payload().to_bytes().into_owned());
            }
        })
        .wait()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut identity: Option<(String, String)> = None;
    let result = (|| -> anyhow::Result<()> {
        while !stop.load(Ordering::Relaxed) {
            for bytes in rx.try_iter().take(32) {
                let Ok(packet) = crate::session_codec::decode(&bytes) else {
                    continue;
                };
                if !identity
                    .as_ref()
                    .is_some_and(|(node, _)| crate::session::follows_views(node))
                    && matches!(packet, Packet::Application { .. })
                {
                    continue;
                }
                ws.send(Message::Binary(bytes.into()))?;
            }
            match ws.read() {
                Ok(Message::Text(_)) => anyhow::bail!("LAN v2 requires binary session frames"),
                Ok(Message::Binary(bytes)) => {
                    let packet = crate::session_codec::decode(&bytes)?;
                    let permitted = match &packet {
                        Packet::Ping { node, host, .. }
                        | Packet::Ready { node, host, .. }
                        | Packet::Started { node, host, .. }
                        | Packet::Request { node, host, .. }
                        | Packet::Leave { node, host } => {
                            identity = Some((node.clone(), host.clone()));
                            true
                        }
                        _ => false,
                    };
                    if permitted {
                        session
                            .put(TOPIC, bytes.to_vec())
                            .wait()
                            .map_err(|e| anyhow::anyhow!("{e}"))?;
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    })();
    if let Some((node, host)) = identity {
        let bytes = crate::session_codec::encode(&Packet::Leave { node, host })?;
        let _ = session.put(TOPIC, bytes).wait();
    }
    let _ = ws.close(None);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_origin_is_scoped_to_viewer_and_local_pages() {
        assert!(origin_allowed("https://dave.thehorners.com"));
        assert!(origin_allowed("http://127.0.0.1:8766"));
        assert!(!origin_allowed("https://dave.thehorners.com.evil.example"));
        assert!(!origin_allowed("null"));
    }
    #[test]
    fn paired_browser_packets_bridge_to_zenoh_and_disconnect_removes_membership() {
        use tungstenite::client::IntoClientRequest;
        let mut config = zenoh::Config::default();
        config
            .insert_json5("scouting/multicast/enabled", "false")
            .unwrap();
        config.insert_json5("listen/endpoints", "[]").unwrap();
        let session = zenoh::open(config).wait().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let stop = Arc::new(AtomicBool::new(false));
        let endpoint = start(session.clone(), port, stop.clone()).unwrap();
        let (tx, rx) = mpsc::sync_channel(16);
        let _sub = session
            .declare_subscriber(TOPIC)
            .callback(move |s| {
                let _ = tx.try_send(s.payload().to_bytes().into_owned());
            })
            .wait()
            .unwrap();
        let mut req = endpoint.into_client_request().unwrap();
        req.headers_mut()
            .insert("Origin", "http://127.0.0.1:8766".parse().unwrap());
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // On Windows accepted sockets inherit the listener's nonblocking mode.
        // Browsers need not send their Upgrade headers immediately after connect.
        std::thread::sleep(Duration::from_millis(150));
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (mut ws, _) = tungstenite::client(req, stream).unwrap();
        ws.send(Message::Binary(
            crate::session_codec::encode(&Packet::Ready {
                node: "browser-test".into(),
                host: "host-test".into(),
                delivery_ms: None,
                application_ready: None,
                rtt: 1.,
                offset: 0.,
                group: 1,
            })
            .unwrap()
            .into(),
        ))
        .unwrap();
        let bytes = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            crate::session_codec::decode(&bytes).unwrap(),
            Packet::Ready { group: 1, .. }
        ));
        let _ = ws.close(None);
        let start = std::time::Instant::now();
        let mut left = false;
        while start.elapsed() < Duration::from_secs(2) {
            if let Ok(bytes) = rx.recv_timeout(Duration::from_millis(100)) {
                if matches!(
                    crate::session_codec::decode(&bytes).unwrap(),
                    Packet::Leave { .. }
                ) {
                    left = true;
                    break;
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        assert!(left);
    }
}
