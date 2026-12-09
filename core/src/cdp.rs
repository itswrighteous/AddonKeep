//! A very small client for the browser's DevTools connection (a WebSocket on 127.0.0.1).
//! Only what is needed to start a page, read it and close the browser. Nothing here ever
//! connects to anything but this computer.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub struct WebSocket {
    stream: TcpStream,
    buf: Vec<u8>,
    frags: Vec<u8>,
    mask_state: u64,
}

fn seed() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    (t ^ (std::process::id() as u64) << 32) | 1
}

impl WebSocket {
    /// `url` looks like `ws://127.0.0.1:9222/devtools/browser/<id>`. Anything that isn't on this
    /// computer is refused.
    pub fn connect(url: &str, timeout: Duration) -> Result<WebSocket, String> {
        let rest = url.strip_prefix("ws://").ok_or("refusing a DevTools address that is not ws://")?;
        let (authority, path) = rest.split_once('/').map(|(a, p)| (a, format!("/{p}"))).unwrap_or((rest, "/".to_string()));
        let (host, port) = authority.rsplit_once(':').ok_or("the DevTools address has no port")?;
        if host != "127.0.0.1" && host != "localhost" {
            return Err("refusing a DevTools address that is not on this computer".into());
        }
        let port: u16 = port.parse().map_err(|_| "the DevTools address has a bad port".to_string())?;
        let stream = TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().unwrap(), timeout).map_err(|e| format!("could not reach the browser ({e})"))?;
        let _ = stream.set_nodelay(true);
        let mut ws = WebSocket { stream, buf: Vec::new(), frags: Vec::new(), mask_state: seed() };
        let key = base64(&ws.random(16));
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n");
        ws.stream.set_write_timeout(Some(timeout)).ok();
        ws.stream.write_all(req.as_bytes()).map_err(|e| format!("lost the connection to the browser ({e})"))?;
        let mut data = Vec::new();
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(at) = find(&data, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..at]).to_string();
                if !head.lines().next().unwrap_or("").contains(" 101 ") {
                    return Err("the browser refused the DevTools connection".into());
                }
                ws.buf = data[at + 4..].to_vec();
                return Ok(ws);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the browser did not answer the DevTools connection".into());
            }
            ws.stream.set_read_timeout(Some(left)).ok();
            let mut chunk = [0u8; 4096];
            match ws.stream.read(&mut chunk) {
                Ok(0) => return Err("the browser closed the DevTools connection".into()),
                Ok(n) => data.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                Err(e) => return Err(format!("lost the connection to the browser ({e})")),
            }
        }
    }

    fn random(&mut self, n: usize) -> Vec<u8> {
        (0..n)
            .map(|_| {
                self.mask_state ^= self.mask_state << 13;
                self.mask_state ^= self.mask_state >> 7;
                self.mask_state ^= self.mask_state << 17;
                (self.mask_state >> 24) as u8
            })
            .collect()
    }

    pub fn send(&mut self, text: &str) -> Result<(), String> {
        let payload = text.as_bytes();
        let mut frame = vec![0x81u8];
        let n = payload.len();
        if n < 126 {
            frame.push(0x80 | n as u8);
        } else if n < 65536 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
        let mask = self.random(4);
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&frame).map_err(|e| format!("lost the connection to the browser ({e})"))
    }

    /// The first complete frame in the buffer (taken out of it), or None. A frame that has only
    /// partly arrived stays untouched.
    fn frame(&mut self) -> Option<(bool, u8, Vec<u8>)> {
        let b = &self.buf;
        if b.len() < 2 {
            return None;
        }
        let (first, second) = (b[0], b[1]);
        let mut size = (second & 0x7f) as usize;
        let mut at = 2;
        if size == 126 {
            if b.len() < 4 {
                return None;
            }
            size = u16::from_be_bytes([b[2], b[3]]) as usize;
            at = 4;
        } else if size == 127 {
            if b.len() < 10 {
                return None;
            }
            size = u64::from_be_bytes(b[2..10].try_into().unwrap()) as usize;
            at = 10;
        }
        let mut mask = None;
        if second & 0x80 != 0 {
            if b.len() < at + 4 {
                return None;
            }
            mask = Some([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            at += 4;
        }
        if b.len() < at + size {
            return None;
        }
        let mut payload = b[at..at + size].to_vec();
        self.buf.drain(..at + size);
        if let Some(m) = mask {
            for (i, x) in payload.iter_mut().enumerate() {
                *x ^= m[i % 4];
            }
        }
        Some((first & 0x80 != 0, first & 0x0f, payload))
    }

    /// One complete text message, or None if nothing complete arrived in time.
    pub fn recv(&mut self, timeout: Duration) -> Result<Option<String>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.frame() {
                None => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    self.stream.set_read_timeout(Some(left.max(Duration::from_millis(5)))).ok();
                    let mut chunk = [0u8; 65536];
                    match self.stream.read(&mut chunk) {
                        Ok(0) => return Err("the browser window was closed".into()),
                        Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
                        Err(e) => return Err(format!("lost the connection to the browser ({e})")),
                    }
                }
                Some((fin, opcode, payload)) => match opcode {
                    0x8 => return Err("the browser window was closed".into()),
                    0x9 => {
                        self.stream.write_all(&[0x8a, 0x80, 0, 0, 0, 0]).map_err(|e| format!("lost the connection to the browser ({e})"))?;
                    }
                    0x0 | 0x1 | 0x2 => {
                        self.frags.extend_from_slice(&payload);
                        if fin {
                            let message = std::mem::take(&mut self.frags);
                            return Ok(Some(String::from_utf8_lossy(&message).to_string()));
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    pub fn close(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// A DevTools command channel: sends `{id, method, params}`, waits for the answer with the same
/// id, and keeps any events that arrive meanwhile.
pub struct Conn {
    ws: WebSocket,
    next: u64,
    pub events: Vec<Value>,
}

impl Conn {
    pub fn open(url: &str, timeout: Duration) -> Result<Conn, String> {
        Ok(Conn { ws: WebSocket::connect(url, timeout)?, next: 0, events: Vec::new() })
    }

    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.ws.send(&json!({ "id": id, "method": method, "params": params }).to_string())?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("the browser did not answer {method} within {} seconds", timeout.as_secs()));
            }
            let Some(raw) = self.ws.recv(left.max(Duration::from_millis(100)))? else { continue };
            let Ok(message) = serde_json::from_str::<Value>(&raw) else { continue };
            if message.get("id").and_then(|v| v.as_u64()) == Some(id) {
                if let Some(err) = message.get("error") {
                    return Err(format!("{method}: {}", err.get("message").and_then(|m| m.as_str()).unwrap_or("error")));
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            if message.get("method").is_some() && self.events.len() < 500 {
                self.events.push(message);
            }
        }
    }

    /// Sends a command without waiting for its answer (used for Browser.close).
    pub fn send_only(&mut self, method: &str) -> Result<(), String> {
        self.next += 1;
        self.ws.send(&json!({ "id": self.next, "method": method }).to_string())
    }

    /// Waits up to `timeout` for the browser to say something and keeps it in `events`.
    pub fn pump(&mut self, timeout: Duration) -> Result<(), String> {
        if let Some(raw) = self.ws.recv(timeout)? {
            if let Ok(message) = serde_json::from_str::<Value>(&raw) {
                if message.get("method").is_some() && self.events.len() < 500 {
                    self.events.push(message);
                }
            }
        }
        Ok(())
    }

    pub fn wait_a_little(&mut self, timeout: Duration) {
        let _ = self.ws.recv(timeout);
    }

    pub fn close(&mut self) {
        self.ws.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn base64_matches_the_standard_examples() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(&[0u8; 16]).len(), 24);
    }

    #[test]
    fn refuses_addresses_that_are_not_on_this_computer() {
        assert!(WebSocket::connect("ws://example.com:9222/x", Duration::from_secs(1)).is_err());
        assert!(WebSocket::connect("wss://127.0.0.1:9222/x", Duration::from_secs(1)).is_err());
        assert!(WebSocket::connect("ws://127.0.0.1/x", Duration::from_secs(1)).is_err());
    }

    /// A tiny echo-style server: answers every command with {"id":..,"result":{"ok":true}} after sending an
    /// event, using a frame split across two writes and a large message.
    #[test]
    fn talks_to_a_server_including_split_and_large_frames() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();
            // read one masked client frame
            let mut h = [0u8; 2];
            s.read_exact(&mut h).unwrap();
            let len = (h[1] & 0x7f) as usize;
            let mut rest = vec![0u8; 4 + len];
            s.read_exact(&mut rest).unwrap();
            let mask = [rest[0], rest[1], rest[2], rest[3]];
            let text: Vec<u8> = rest[4..].iter().enumerate().map(|(i, x)| x ^ mask[i % 4]).collect();
            let msg: Value = serde_json::from_slice(&text).unwrap();
            let id = msg["id"].as_u64().unwrap();
            let server = |text: &str| {
                let p = text.as_bytes();
                let mut f = vec![0x81u8];
                if p.len() < 126 {
                    f.push(p.len() as u8);
                } else {
                    f.push(126);
                    f.extend_from_slice(&(p.len() as u16).to_be_bytes());
                }
                f.extend_from_slice(p);
                f
            };
            s.write_all(&server(&json!({"method":"Target.targetCreated","params":{}}).to_string())).unwrap();
            let big = "x".repeat(5000);
            let reply = server(&json!({"id": id, "result": {"ok": true, "big": big}}).to_string());
            let (a, b2) = reply.split_at(3);
            s.write_all(a).unwrap();
            s.flush().unwrap();
            std::thread::sleep(Duration::from_millis(100));
            s.write_all(b2).unwrap();
            std::thread::sleep(Duration::from_millis(200));
        });
        let mut c = Conn::open(&format!("ws://127.0.0.1:{port}/devtools/browser/x"), Duration::from_secs(3)).unwrap();
        let r = c.call("Test.go", json!({"a": 1}), Duration::from_secs(5)).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["big"].as_str().unwrap().len(), 5000);
        assert_eq!(c.events.len(), 1);
        t.join().unwrap();
    }
}
