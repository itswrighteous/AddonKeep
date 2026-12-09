//! A stand-in for CurseForge's public pages, served on 127.0.0.1, shaped like the real pages as
//! far as the Windows test showed: file rows that start with the type letter (R / B / A), the file
//! name, the game version(s), the flavor, the size, the downloads and the date, a sidebar with
//! "Project ID", and "Showing 1 - 50 of N results". It is NOT CurseForge: it can only show that
//! the app reads pages of this shape correctly.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct File {
    pub id: u32,
    pub kind: char,
    pub name: String,
    pub versions: Vec<String>,
    pub flavor: String,
    pub date: String,
    pub type_id: u32,
    /// Shown in the table as "first +N", and in full on the file's own page.
    pub abbreviated: bool,
}

#[derive(Clone)]
pub struct Project {
    pub id: u32,
    pub slug: String,
    pub name: String,
    pub files: Vec<File>,
    /// The page shows this Project ID instead of the real one (a wrong project).
    pub shows_id: Option<u32>,
    /// Seconds a "Just a moment..." page is shown before the real page replaces it.
    pub challenge_secs: f64,
    /// The bytes served for every file's Download address (None: the Download address is a 404).
    pub download: Option<Vec<u8>>,
    /// The Download address redirects to this host name instead of staying on the site (a refused source).
    pub download_host: Option<String>,
    /// The file page shows no Download link at all.
    pub no_download_link: bool,
}

pub fn file(id: u32, kind: char, name: &str, versions: &[&str], flavor: &str, date: &str) -> File {
    let type_id = match flavor { "Forever" => 88568, "Retail" => 517, "Classic" => 67408, _ => 0 };
    File { id, kind, name: name.into(), versions: versions.iter().map(|s| s.to_string()).collect(), flavor: flavor.into(), date: date.into(), type_id, abbreviated: false }
}

pub fn project(id: u32, slug: &str, name: &str, files: Vec<File>) -> Project {
    Project { id, slug: slug.into(), name: name.into(), files, shows_id: None, challenge_secs: 0.0, download: None, download_host: None, no_download_link: false }
}

pub struct Server {
    pub base: String,
    pub hits: Arc<Mutex<Vec<String>>>,
}

fn query(q: &str, key: &str) -> Option<String> {
    q.split('&').find_map(|p| p.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
}

fn row(slug: &str, f: &File) -> String {
    let shown = if f.abbreviated { format!("{} +{}", f.versions[0], f.versions.len() - 1) } else { String::new() };
    let versions: String = if f.abbreviated { format!("<span>{shown}</span>") } else { f.versions.iter().map(|v| format!("<span>{v}</span>")).collect() };
    format!(
        "<div class=\"file-row\"><span>{}</span><a href=\"/wow/addons/{slug}/files/{}\">{}</a>{versions}<span>{}</span><span>24.4 MB</span><span>6.0K</span><span>{}</span></div>",
        f.kind, f.id, f.name, f.flavor, f.date
    )
}

fn page(p: &Project, q: &str) -> String {
    let version = query(q, "version");
    let tid: Option<u32> = query(q, "gameVersionTypeId").and_then(|v| v.parse().ok());
    let alpha = query(q, "showAlphaFiles").as_deref() == Some("show");
    let pg: usize = query(q, "page").and_then(|v| v.parse().ok()).unwrap_or(1);
    let size: usize = query(q, "pageSize").and_then(|v| v.parse().ok()).unwrap_or(50);
    let list: Vec<&File> = p
        .files
        .iter()
        .filter(|f| alpha || f.kind != 'A')
        .filter(|f| version.as_ref().map(|v| f.versions.iter().any(|x| x == v)).unwrap_or(true))
        .filter(|f| tid.map(|t| f.type_id == t).unwrap_or(true))
        .collect();
    let total = list.len();
    let start = (pg - 1) * size;
    let slice: Vec<&&File> = list.iter().skip(start).take(size).collect();
    let rows: String = slice.iter().map(|f| row(&p.slug, f)).collect();
    let shown_id = p.shows_id.unwrap_or(p.id);
    let showing = if total == 0 { "Showing 0 - 0 of 0 results".to_string() } else { format!("Showing {} - {} of {} results", start + 1, start + slice.len(), total) };
    let all_versions: String = p.files.iter().flat_map(|f| f.versions.iter()).map(|v| format!("<li>{v}</li>")).collect();
    layout(p, &format!(
        "<title>{} - Files - World of Warcraft Addons</title>",
        p.name
    ), &format!(
        "<main><h1>{}</h1><div class=\"table\"><div class=\"head\"><span>Type</span><span>Name</span></div>{rows}</div><p>{showing}</p></main><aside><h3>About Project</h3><p>Project ID: {shown_id}</p><ul>{all_versions}</ul></aside>",
        p.name
    ))
}

fn detail(p: &Project, id: u32) -> String {
    let Some(f) = p.files.iter().find(|f| f.id == id) else { return "<title>404</title><body>Not found</body>".into() };
    let versions: String = f.versions.iter().map(|v| format!("<li>{v}</li>")).collect();
    let shown_id = p.shows_id.unwrap_or(p.id);
    // the page's own Download link (absent when the project's `no_download_link` is set)
    let link = if p.no_download_link { String::new() } else { format!("<a class=\"btn\" href=\"/wow/addons/{}/download/{}\">Download</a>", p.slug, f.id) };
    layout(p, &format!("<title>{} - Files - {}</title>", f.name, p.name), &format!(
        "<main><h1>{}</h1>{link}<section><h2>File Detail</h2><dl><dt>File ID</dt><dd>{}</dd><dt>Type</dt><dd>{}</dd><dt>Flavor</dt><dd>{}</dd></dl><h3>Supported game versions</h3><ul>{versions}</ul></section><h2>What's new</h2><p>Fixed 9.9.9 thing</p></main><aside><p>Project ID: {shown_id}</p></aside>",
        f.name, f.id, f.kind, f.flavor
    ))
}

fn layout(p: &Project, head: &str, body: &str) -> String {
    if p.challenge_secs > 0.0 {
        // the real page only appears after a while, replacing the check
        let ms = (p.challenge_secs * 1000.0) as u64;
        let html = body.replace('\\', "\\\\").replace('`', "\\`").replace("${", "\\${");
        return format!("<html><head><title>Just a moment...</title></head><body><h1>Verifying you are human. This may take a few seconds.</h1><script>setTimeout(()=>{{document.title=`{}`;document.body.innerHTML=`{}`}},{ms})</script></body></html>",
            head.replace("<title>", "").replace("</title>", ""), html);
    }
    format!("<html><head>{head}</head><body>{body}</body></html>")
}

pub fn serve(projects: Vec<Project>) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(Mutex::new(Vec::new()));
    let h2 = hits.clone();
    std::thread::spawn(move || {
        for stream in l.incoming() {
            let Ok(mut s) = stream else { continue };
            let projects = projects.clone();
            let hits = h2.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let target = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                hits.lock().unwrap().push(target.clone());
                let (path, q) = target.split_once('?').unwrap_or((&target, ""));
                // Download address -> redirect to the file (as the real site hands over to its file host);
                // the file itself is served as an attachment.
                if let Some(rest) = path.strip_prefix("/wow/addons/") {
                    let parts: Vec<&str> = rest.split('/').collect();
                    if let [slug, "download", id] = parts.as_slice() {
                        let found = projects.iter().find(|p| p.slug == *slug);
                        let reply = match found {
                            Some(p) if p.download.is_some() => {
                                let host = p.download_host.clone().map(|h| format!("http://{h}:{port}")).unwrap_or_default();
                                format!("HTTP/1.1 302 Found\r\nLocation: {host}/cdn/{id}.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            }
                            // a project whose Download address shows an ordinary page and starts nothing
                            Some(_) => {
                                let body = "<html><head><title>Download</title></head><body>Your download has moved.</body></html>";
                                format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                            }
                            None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                        };
                        let _ = s.write_all(reply.as_bytes());
                        return;
                    }
                }
                if let Some(file) = path.strip_prefix("/cdn/") {
                    let bytes = projects.iter().find_map(|p| p.download.clone()).filter(|_| file.ends_with(".zip"));
                    let reply = match bytes {
                        Some(b) => {
                            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Disposition: attachment; filename=\"Addon-{file}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
                            let _ = s.write_all(&b);
                            return;
                        }
                        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    };
                    let _ = s.write_all(reply.as_bytes());
                    return;
                }
                let (status, loc, body): (&str, Option<String>, String) = if let Some(id) = path.strip_prefix("/projects/") {
                    match projects.iter().find(|p| p.id.to_string() == id) {
                        Some(p) => ("302 Found", Some(format!("/wow/addons/{}", p.slug)), String::new()),
                        None => ("404 Not Found", None, "<title>404</title>".into()),
                    }
                } else if let Some(rest) = path.strip_prefix("/wow/addons/") {
                    let parts: Vec<&str> = rest.split('/').collect();
                    match projects.iter().find(|p| p.slug == parts[0]) {
                        None => ("404 Not Found", None, "<title>404 - Not found</title><body>Not found</body>".into()),
                        Some(p) => match parts.as_slice() {
                            [_] => ("200 OK", None, layout(p, &format!("<title>{} - World of Warcraft Addons</title>", p.name), &format!("<main><h1>{}</h1></main><aside><p>Project ID: {}</p></aside>", p.name, p.shows_id.unwrap_or(p.id)))),
                            [_, "files", "all"] => ("200 OK", None, page(p, q)),
                            [_, "files", id] => ("200 OK", None, detail(p, id.parse().unwrap_or(0))),
                            _ => ("404 Not Found", None, "<title>404</title>".into()),
                        },
                    }
                } else {
                    ("404 Not Found", None, "<title>404</title>".into())
                };
                let loc = loc.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
                let _ = write!(s, "HTTP/1.1 {status}\r\n{loc}Content-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    Server { base: format!("http://127.0.0.1:{port}"), hits }
}
