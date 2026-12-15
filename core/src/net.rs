//! The only place the app talks to the internet. Nothing here runs by itself: it is called
//! when you ask for something online (for now: checking a GitHub repository).
//!
//! Rules, all of them enforced here and tested:
//! - only addresses on an allow-list of hosts, and only `https` (tests use a local server);
//! - redirects are followed (at most 3) but only to hosts on the same allow-list;
//! - a time limit on every request and a size limit on every answer;
//! - failures come back as plain sentences, never as raw error text.

use std::io::Read;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("AddonKeep/", env!("CARGO_PKG_VERSION"), " (personal addon tool)");
/// Hosts the app may contact for GitHub checks.
pub const GITHUB_HOSTS: &[&str] = &["api.github.com", "github.com"];
/// WoWInterface's public API (documented, no key) and the host its files come from.
pub const WOWI_API_HOSTS: &[&str] = &["api.mmoui.com"];
pub const WOWI_DOWNLOAD_HOSTS: &[&str] = &["cdn.wowinterface.com"];
/// Hosts a GitHub release file may come from: github.com hands the download over to its own file hosts.
pub const GITHUB_DOWNLOAD_HOSTS: &[&str] = &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com", "github-releases.githubusercontent.com"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// The address is not one the app is allowed to contact.
    Blocked(String),
    /// Couldn't connect (offline, DNS failure, timeout, refused).
    Offline(String),
    /// The server answered with an error status.
    Status(u16),
    /// GitHub's request limit was reached; minutes until it resets, when it said.
    RateLimited(Option<u64>),
    /// The answer was bigger than the limit.
    TooBig,
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Blocked(host) => write!(f, "The app is not allowed to contact {host}."),
            NetError::Offline(host) => write!(f, "Couldn't reach {host}. Check your internet connection and try again."),
            NetError::RateLimited(Some(m)) => write!(f, "GitHub's request limit was reached. It resets in about {m} minute{}.", if *m == 1 { "" } else { "s" }),
            NetError::RateLimited(None) => write!(f, "GitHub's request limit was reached. Wait a few minutes and try again."),
            NetError::Status(code) => write!(f, "The server answered with an error ({code})."),
            NetError::TooBig => write!(f, "The answer was larger than the app accepts, so it was ignored."),
            NetError::Other(m) => write!(f, "{m}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone)]
pub struct Client {
    allowed: Vec<String>,
    https_only: bool,
    timeout: Duration,
    max_bytes: usize,
}

impl Client {
    /// A client that may only contact the given hosts, over https.
    pub fn new(allowed: &[&str]) -> Client {
        Client {
            allowed: allowed.iter().map(|h| h.to_ascii_lowercase()).collect(),
            https_only: true,
            timeout: Duration::from_secs(12),
            max_bytes: 2 * 1024 * 1024,
        }
    }

    /// A bigger answer limit (for the public addon index, a few megabytes of CSV).
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Client {
        self.max_bytes = max_bytes;
        self
    }

    /// A longer time for one answer (the full WoWInterface list is a few megabytes).
    pub fn with_timeout(mut self, timeout: Duration) -> Client {
        self.timeout = timeout;
        self
    }

    /// WoWInterface's complete list of addons (about 6 MB of JSON).
    pub fn wowi_list() -> Client {
        Client::new(WOWI_API_HOSTS).with_max_bytes(24 * 1024 * 1024).with_timeout(Duration::from_secs(90))
    }

    pub fn github() -> Client {
        Client::new(GITHUB_HOSTS)
    }

    pub fn wowi() -> Client {
        Client::new(WOWI_API_HOSTS)
    }

    /// For the files WoWInterface hands out.
    pub fn wowi_files() -> Client {
        Client::new(WOWI_DOWNLOAD_HOSTS)
    }

    /// For release files and their `release.json`: github.com and the hosts it hands downloads to.
    pub fn github_files() -> Client {
        Client::new(GITHUB_DOWNLOAD_HOSTS)
    }

    /// Only for the tests of other modules: plain http to one local host, with a generous time limit.
    #[cfg(test)]
    pub(crate) fn for_tests_files(host: &str) -> Client {
        Client { allowed: vec![host.to_string()], https_only: false, timeout: Duration::from_secs(5), max_bytes: 64 * 1024 }
    }

    #[cfg(test)]
    pub(crate) fn for_tests(host: &str) -> Client {
        Client { allowed: vec![host.to_string()], https_only: false, timeout: Duration::from_millis(600), max_bytes: 1000 }
    }

    /// GET a page. 404 comes back as a normal response (`status` 404) so callers can say
    /// "not found"; other error statuses become errors.
    pub fn get(&self, url: &str) -> Result<Response, NetError> {
        self.get_accept(url, "application/vnd.github+json")
    }

    /// `get` with another `Accept` header (for plain files such as a release's release.json).
    pub fn get_accept(&self, url: &str, accept: &str) -> Result<Response, NetError> {
        let mut current = url.to_string();
        for _ in 0..=3 {
            let (scheme, host) = split_url(&current).ok_or_else(|| NetError::Other("That isn't a valid web address.".into()))?;
            if (self.https_only && scheme != "https") || !self.allowed.iter().any(|h| *h == host) {
                return Err(NetError::Blocked(host));
            }
            let agent = ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(self.timeout)
                .timeout(self.timeout)
                .user_agent(USER_AGENT)
                .build();
            let result = agent.get(&current).set("Accept", accept).call();
            let resp = match result {
                Ok(r) => r,
                Err(ureq::Error::Status(code, r)) => {
                    if code == 404 {
                        return Ok(Response { status: 404, body: String::new() });
                    }
                    if (300..400).contains(&code) {
                        r
                    } else if code == 429 || (code == 403 && r.header("x-ratelimit-remaining") == Some("0")) {
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                        let minutes = r.header("x-ratelimit-reset").and_then(|v| v.trim().parse::<u64>().ok()).map(|at| at.saturating_sub(now).div_ceil(60).max(1));
                        return Err(NetError::RateLimited(minutes));
                    } else {
                        return Err(NetError::Status(code));
                    }
                }
                Err(ureq::Error::Transport(_)) => return Err(NetError::Offline(host)),
            };
            let status = resp.status();
            if (300..400).contains(&status) {
                let Some(loc) = resp.header("Location") else {
                    return Err(NetError::Other("The server sent a redirect without saying where.".into()));
                };
                current = if loc.contains("://") {
                    loc.to_string()
                } else {
                    // a relative redirect stays on the same server (keeping its port, if any)
                    let (_, rest) = current.split_once("://").unwrap_or(("", ""));
                    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
                    format!("{scheme}://{authority}{loc}")
                };
                continue;
            }
            let mut body = Vec::new();
            resp.into_reader().take(self.max_bytes as u64 + 1).read_to_end(&mut body).map_err(|_| NetError::Offline(host.clone()))?;
            if body.len() > self.max_bytes {
                return Err(NetError::TooBig);
            }
            return Ok(Response { status, body: String::from_utf8_lossy(&body).into_owned() });
        }
        Err(NetError::Other("The server redirected too many times.".into()))
    }

    /// Downloads a file (binary-safe) into `dest`, with the same rules as `get`: allowed hosts only, https
    /// only, at most 3 redirects and only to allowed hosts. At most `max_bytes` are accepted; a bigger or
    /// failed download leaves no file behind. The file is written under a temporary name and renamed
    /// only when it is complete. Returns the size.
    pub fn download(&self, url: &str, dest: &std::path::Path, max_bytes: u64, patience: Duration) -> Result<u64, NetError> {
        let mut current = url.to_string();
        for _ in 0..=3 {
            let (scheme, host) = split_url(&current).ok_or_else(|| NetError::Other("That isn't a valid web address.".into()))?;
            if (self.https_only && scheme != "https") || !self.allowed.iter().any(|h| *h == host) {
                return Err(NetError::Blocked(host));
            }
            let agent = ureq::AgentBuilder::new().redirects(0).timeout_connect(self.timeout).timeout_read(self.timeout.max(Duration::from_secs(20))).timeout(patience).user_agent(USER_AGENT).build();
            let resp = match agent.get(&current).set("Accept", "application/octet-stream").call() {
                Ok(r) => r,
                Err(ureq::Error::Status(code, r)) => {
                    if (300..400).contains(&code) {
                        r
                    } else if code == 404 {
                        return Err(NetError::Other("The file is no longer there (404).".into()));
                    } else if code == 429 || (code == 403 && r.header("x-ratelimit-remaining") == Some("0")) {
                        return Err(NetError::RateLimited(None));
                    } else {
                        return Err(NetError::Status(code));
                    }
                }
                Err(ureq::Error::Transport(_)) => return Err(NetError::Offline(host)),
            };
            let status = resp.status();
            if (300..400).contains(&status) {
                let Some(loc) = resp.header("Location") else {
                    return Err(NetError::Other("The server sent a redirect without saying where.".into()));
                };
                current = if loc.contains("://") {
                    loc.to_string()
                } else {
                    let (_, rest) = current.split_once("://").unwrap_or(("", ""));
                    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
                    format!("{scheme}://{authority}{loc}")
                };
                continue;
            }
            if resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok()).is_some_and(|n| n > max_bytes) {
                return Err(NetError::TooBig);
            }
            if let Some(dir) = dest.parent() {
                std::fs::create_dir_all(dir).map_err(|e| NetError::Other(format!("Couldn't create the download folder ({e}).")))?;
            }
            let part = dest.with_extension("part");
            let result = (|| -> Result<u64, NetError> {
                let mut out = std::fs::File::create(&part).map_err(|e| NetError::Other(format!("Couldn't write the download ({e}).")))?;
                let copied = std::io::copy(&mut resp.into_reader().take(max_bytes + 1), &mut out).map_err(|_| NetError::Offline(host.clone()))?;
                if copied > max_bytes {
                    return Err(NetError::TooBig);
                }
                out.sync_all().map_err(|e| NetError::Other(format!("Couldn't write the download ({e}).")))?;
                Ok(copied)
            })();
            return match result {
                Ok(n) => std::fs::rename(&part, dest).map(|_| n).map_err(|e| {
                    let _ = std::fs::remove_file(&part);
                    NetError::Other(format!("Couldn't finish the download ({e})."))
                }),
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    Err(e)
                }
            };
        }
        Err(NetError::Other("The server redirected too many times.".into()))
    }
}

/// `(scheme, host)` of a plain http(s) address, or nothing when it looks odd
/// (no scheme, a user name in it, an empty host).
fn split_url(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') {
        return None;
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { authority });
    if host.is_empty() {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), host.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A tiny local server: answers each connection with the next canned reply.
    fn serve(replies: Vec<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for reply in replies {
                let Ok((mut s, _)) = listener.accept() else { return };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}")
    }
    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn reads_a_normal_answer() {
        let base = serve(vec![ok("hello")]);
        let r = Client::for_tests("127.0.0.1").get(&format!("{base}/x")).unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "hello"));
    }

    #[test]
    fn not_found_is_a_normal_answer_and_other_errors_are_errors() {
        let base = serve(vec!["HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(), "HTTP/1.1 500 Oops\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]);
        let c = Client::for_tests("127.0.0.1");
        assert_eq!(c.get(&format!("{base}/a")).unwrap().status, 404);
        assert_eq!(c.get(&format!("{base}/b")).unwrap_err(), NetError::Status(500));
    }

    #[test]
    fn a_used_up_request_limit_says_when_it_resets() {
        let soon = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 600;
        let base = serve(vec![
            format!("HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {soon}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 429 Too Many\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ]);
        let c = Client::for_tests("127.0.0.1");
        let e = c.get(&format!("{base}/a")).unwrap_err();
        assert!(matches!(e, NetError::RateLimited(Some(m)) if (9..=11).contains(&m)), "{e:?}");
        assert!(e.to_string().contains("resets in about"));
        assert_eq!(c.get(&format!("{base}/b")).unwrap_err(), NetError::Status(403), "a plain 403 is not a rate limit");
        assert_eq!(c.get(&format!("{base}/c")).unwrap_err(), NetError::RateLimited(None));
    }

    #[test]
    fn follows_a_redirect_on_an_allowed_host() {
        let base = serve(vec!["HTTP/1.1 301 Moved\r\nLocation: /new\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(), ok("moved")]);
        assert_eq!(Client::for_tests("127.0.0.1").get(&format!("{base}/old")).unwrap().body, "moved");
    }

    #[test]
    fn refuses_a_redirect_to_another_host() {
        let base = serve(vec!["HTTP/1.1 302 Found\r\nLocation: http://evil.example/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]);
        assert_eq!(Client::for_tests("127.0.0.1").get(&format!("{base}/old")).unwrap_err(), NetError::Blocked("evil.example".into()));
    }

    #[test]
    fn stops_a_redirect_loop() {
        let loop_reply = "HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
        let base = serve(vec![loop_reply; 6]);
        assert!(matches!(Client::for_tests("127.0.0.1").get(&format!("{base}/a")), Err(NetError::Other(_))));
    }

    #[test]
    fn refuses_too_big_answers() {
        let base = serve(vec![ok(&"x".repeat(5000))]);
        assert_eq!(Client::for_tests("127.0.0.1").get(&format!("{base}/big")).unwrap_err(), NetError::TooBig);
    }

    #[test]
    fn refuses_hosts_and_schemes_that_are_not_allowed_without_connecting() {
        let c = Client::github();
        assert_eq!(c.get("https://example.com/x").unwrap_err(), NetError::Blocked("example.com".into()));
        assert_eq!(c.get("http://api.github.com/x").unwrap_err(), NetError::Blocked("api.github.com".into()));
        assert!(matches!(c.get("https://api.github.com@evil.example/x"), Err(NetError::Other(_))));
        assert!(matches!(c.get("not a url"), Err(NetError::Other(_))));
        // a look-alike host is not the allowed host
        assert!(matches!(c.get("https://api.github.com.evil.example/x"), Err(NetError::Blocked(_))));
    }

    #[test]
    fn unreachable_servers_and_silence_become_plain_sentences() {
        // a port nothing listens on
        let port = { let l = TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
        let e = Client::for_tests("127.0.0.1").get(&format!("http://127.0.0.1:{port}/")).unwrap_err();
        assert!(matches!(e, NetError::Offline(_)) && e.to_string().contains("internet connection"));
        // a server that accepts and never answers hits the time limit
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        std::thread::spawn(move || { let _c = l.accept(); std::thread::sleep(Duration::from_secs(3)); });
        let t = std::time::Instant::now();
        assert!(matches!(Client::for_tests("127.0.0.1").get(&format!("http://127.0.0.1:{p}/")), Err(NetError::Offline(_))));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn splits_addresses_safely() {
        assert_eq!(split_url("https://API.GitHub.com/repos/a/b"), Some(("https".into(), "api.github.com".into())));
        assert_eq!(split_url("http://127.0.0.1:8080/x"), Some(("http".into(), "127.0.0.1".into())));
        assert_eq!(split_url("https://user@host/x"), None);
        assert_eq!(split_url("https:///x"), None);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("net-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_download_is_written_whole_or_not_at_all() {
        let c = Client::for_tests_files("127.0.0.1");
        let dir = temp("ok");
        // a normal file, followed through a redirect on the same host
        let body = vec![7u8; 5000];
        let ok = format!("HTTP/1.1 200 OK
Content-Length: {}
Connection: close

", body.len());
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let b2 = body.clone();
        std::thread::spawn(move || {
            for (i, stream) in l.incoming().enumerate() {
                let Ok(mut s) = stream else { return };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                if i == 0 {
                    let _ = s.write_all(b"HTTP/1.1 302 Found
Location: /file
Content-Length: 0
Connection: close

");
                } else {
                    let _ = s.write_all(ok.as_bytes());
                    let _ = s.write_all(&b2);
                }
            }
        });
        let dest = dir.join("out.zip");
        let n = c.download(&format!("http://127.0.0.1:{port}/start"), &dest, 10_000, Duration::from_secs(5)).unwrap();
        assert_eq!((n, std::fs::read(&dest).unwrap()), (5000, body));
        assert!(!dest.with_extension("part").exists());
        // bigger than allowed: refused, nothing left behind
        let dest2 = dir.join("big.zip");
        let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let p2 = l2.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l2.accept() else { return };
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            // no Content-Length: the size is only known by reading
            let _ = s.write_all(b"HTTP/1.1 200 OK
Connection: close

");
            let _ = s.write_all(&vec![1u8; 4000]);
        });
        assert_eq!(c.download(&format!("http://127.0.0.1:{p2}/x"), &dest2, 1000, Duration::from_secs(5)), Err(NetError::TooBig));
        assert!(!dest2.exists() && !dest2.with_extension("part").exists());
        // a declared size that is too big is refused before anything is written
        let l3 = TcpListener::bind("127.0.0.1:0").unwrap();
        let p3 = l3.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l3.accept() else { return };
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK
Content-Length: 999999
Connection: close

");
        });
        let dest3 = dir.join("declared.zip");
        assert_eq!(c.download(&format!("http://127.0.0.1:{p3}/x"), &dest3, 1000, Duration::from_secs(5)), Err(NetError::TooBig));
        assert!(!dest3.exists());
        // another host is never contacted, whether asked for directly or through a redirect
        assert!(matches!(c.download("http://evil.example/a.zip", &dir.join("e.zip"), 100, Duration::from_secs(1)), Err(NetError::Blocked(h)) if h == "evil.example"));
        let l4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let p4 = l4.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let Ok((mut s, _)) = l4.accept() else { return };
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 302 Found
Location: http://evil.example/a.zip
Content-Length: 0
Connection: close

");
        });
        assert!(matches!(c.download(&format!("http://127.0.0.1:{p4}/x"), &dir.join("r.zip"), 100, Duration::from_secs(1)), Err(NetError::Blocked(_))));
        // the real GitHub download hosts are exactly the allow-list, over https only
        let g = Client::github_files();
        assert!(matches!(g.download("http://github.com/a/b/releases/download/v1/x.zip", &dir.join("g.zip"), 100, Duration::from_secs(1)), Err(NetError::Blocked(_))));
        assert!(matches!(g.download("https://example.com/x.zip", &dir.join("g.zip"), 100, Duration::from_secs(1)), Err(NetError::Blocked(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
