//! A web page that shows one folder and, if allowed, takes uploads. Listens on 127.0.0.1 only.
//!
//! There is no login: to reach it from other devices, put a reverse proxy that handles login in front.
//! Pages are templates from ui/ with JSON inserted; the scripts in the templates do the drawing.

mod assets;
mod files;
mod index;
pub mod text;
mod upload;
mod zip;

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, StatusCode};

use assets::Assets;
use files::{gather, list_dir, resolve, subtitle, Entry, Thumbs, APP};
use index::{Index, RECENT, RECENT_MAX};
use text::{
    content_type, ext, kind, nfc, parse_range, quote, to_vtt, unquote, Range, ACTIVE, PROSE,
    TEXT_MAX,
};
use upload::{Piece, Uploads};

pub use files::{ffmpeg, SIPS};

pub const PORT: u16 = 7792;
pub const TITLE: &str = "Files";

pub struct Config {
    /// Folder to show.
    pub root: PathBuf,
    /// 0 picks a free port.
    pub port: u16,
    /// Name of the top folder.
    pub title: String,
    /// Hosts to accept besides `localhost` and `127.0.0.1`.
    pub allow: Vec<String>,
    /// Whether files can be uploaded.
    pub upload: bool,
    /// Folder where thumbnails are kept.
    pub cache: PathBuf,
    /// Read page templates and parts from this folder (ui/, vendor/) instead of the binary.
    pub assets: Option<PathBuf>,
}

pub struct Server {
    http: tiny_http::Server,
    app: Arc<App>,
    port: u16,
}

impl Server {
    pub fn bind(cfg: Config) -> io::Result<Server> {
        let root = fs::canonicalize(&cfg.root)?;
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
        }
        let http = tiny_http::Server::http(("127.0.0.1", cfg.port)).map_err(io::Error::other)?;
        let port = http.server_addr().to_ip().map_or(cfg.port, |a| a.port());
        // Any other Host is refused (DNS rebinding)
        let mut hosts: HashSet<String> = cfg.allow.iter().map(|h| h.to_lowercase()).collect();
        hosts.extend([format!("localhost:{port}"), format!("127.0.0.1:{port}")]);
        let index = Arc::new(Index::new(&root));
        let warm = index.clone();
        std::thread::spawn(move || warm.warm()); // walk ahead of time so that the first search does not wait
        let app = App {
            root,
            title: cfg.title,
            hosts,
            index,
            thumbs: Thumbs::new(cfg.cache.join("thumbs")),
            assets: Assets::new(cfg.assets),
            zips: Mutex::default(),
            uploads: cfg.upload.then(Uploads::default),
        };
        Ok(Server {
            http,
            app: Arc::new(app),
            port,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Handles each request on its own thread. Never returns.
    pub fn run(self) {
        for req in self.http.incoming_requests() {
            let app = self.app.clone();
            let _ = std::thread::Builder::new().spawn(move || app.handle(req));
        }
    }
}

struct App {
    root: PathBuf,
    title: String,
    hosts: HashSet<String>,
    index: Arc<Index>,
    thumbs: Thumbs,
    assets: Assets,
    zips: Mutex<(u64, VecDeque<Packed>)>, // last number, recent selections
    uploads: Option<Uploads>,             // None: not allowed
}

/// A selection waiting to be downloaded as a ZIP: number, file name, content.
type Packed = (u64, String, Vec<zip::Item>);
const ZIPS_MAX: usize = 16;
const PICK_MAX: u64 = 1_000_000; // bytes of a selection

/// How to send one file or part.
struct Serve<'a> {
    name: &'a str,
    ours: bool, // a page part, not the user's file
    download: bool,
}

impl App {
    fn handle(&self, req: Request) {
        let post = *req.method() == Method::Post;
        let picking = post && req.url().ends_with("/?pick");
        let uploading = post && req.url().contains("/?upload=");
        if !picking && !uploading && !matches!(req.method(), Method::Get | Method::Head) {
            return send(req, 405, "only GET is supported", TEXT_PLAIN, &[]);
        }
        if !self
            .hosts
            .contains(&header(&req, "Host").unwrap_or_default().to_lowercase())
        {
            return send(req, 403, "forbidden", TEXT_PLAIN, &[]);
        }
        let url = req.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let qs = Query::parse(query);

        if let Some(rest) = path.strip_prefix(&format!("/{APP}/")) {
            let key = unquote(rest).filter(|k| {
                !k.split('/')
                    .any(|p| p.is_empty() || p.starts_with('.') || p.contains('\\'))
            });
            return match key.and_then(|k| {
                self.assets
                    .get(&format!("vendor/{k}"))
                    .map(|found| (k, found))
            }) {
                Some((k, (bytes, modified))) => {
                    let size = bytes.len() as u64;
                    let open = |start| {
                        let mut c = Cursor::new(bytes);
                        c.set_position(start);
                        Ok(Box::new(c) as Box<dyn Read + Send>)
                    };
                    blob(
                        req,
                        size,
                        modified,
                        open,
                        Serve {
                            name: &k,
                            ours: true,
                            download: false,
                        },
                    )
                }
                None => send(req, 404, "not found", TEXT_PLAIN, &[]),
            };
        }

        let Some(real) = resolve(&self.root, path) else {
            return send(req, 404, "not found", TEXT_PLAIN, &[]);
        };
        let parts: Vec<String> = real
            .strip_prefix(&self.root)
            .into_iter()
            .flat_map(|p| p.components())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();

        if real.is_dir() {
            if !path.ends_with('/') {
                let tail = if query.is_empty() {
                    String::new()
                } else {
                    format!("?{query}")
                };
                return send(
                    req,
                    301,
                    "",
                    TEXT_PLAIN,
                    &[("Location", format!("{path}/{tail}"))],
                );
            }
            if picking {
                return self.pick(req, path, parts.last());
            }
            if uploading {
                return self.upload(req, &real, &qs);
            }
            if let Some(id) = qs.get("zip") {
                return self.zip(req, id);
            }
            if qs.has("json") && !["q", "recent"].iter().any(|k| qs.has(k)) {
                let body = json!({"entries": rows(&list_dir(&self.root, &real))}).to_string();
                return send(req, 200, body, "application/json; charset=utf-8", &[]);
            }
            if qs.has("json") {
                let (sub, q) = (parts.join("/"), qs.get("q").unwrap_or_default());
                let (found, cut) = if let Some(n) = qs.get("recent") {
                    let n = if !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) {
                        n.parse().unwrap_or(RECENT_MAX).min(RECENT_MAX)
                    } else {
                        RECENT
                    };
                    (self.index.recent(&sub, n, qs.has("all")), false)
                } else if qs.has("text") {
                    self.index.grep(&sub, q)
                } else {
                    self.index.search(&sub, q)
                };
                let body = json!({"entries": rows(&found), "truncated": cut}).to_string();
                return send(req, 200, body, "application/json; charset=utf-8", &[]);
            }
            let crumbs: Vec<String> = parts.iter().map(|p| nfc(p)).collect();
            let data = json!({"version": env!("CARGO_PKG_VERSION"), "title": self.title, "crumbs": crumbs, "upload": self.uploads.is_some(), "entries": rows(&list_dir(&self.root, &real))});
            return send(req, 200, self.page("list.html", &data), TEXT_HTML, &[]);
        }

        if picking || uploading {
            return send(req, 404, "not found", TEXT_PLAIN, &[]);
        }
        let name = parts.last().map_or("", |n| n.as_str());
        let e = ext(name);
        if qs.has("view") && !kind(name).is_empty() {
            let near: Vec<Value> = real
                .parent()
                .map(|dir| list_dir(&self.root, dir))
                .unwrap_or_default()
                .iter()
                .filter(|e| !e.kind.is_empty())
                .map(|e| json!({"name": e.name, "href": e.href, "kind": e.kind}))
                .collect();
            let data = json!({
                "name": nfc(name), "kind": kind(name), "href": quote(name),
                "size": fs::metadata(&real).map_or(0, |m| m.len()),
                "md": e == ".md", "prose": PROSE.contains(&e.as_str()),
                "sub": if kind(name) == "video" { quote(&subtitle(&real)) } else { String::new() },
                "parent": if parts.len() > 1 { nfc(&parts[parts.len() - 2]) } else { self.title.clone() },
                "app": format!("{}{APP}/", "../".repeat(parts.len().saturating_sub(1))),
                "frames": kind(name) == "video" && self.thumbs.has_frames(),
                "near": near,
            });
            return send(req, 200, self.page("view.html", &data), TEXT_HTML, &[]);
        }
        if qs.has("thumb") && kind(name) == "image" {
            if let Some(small) = self.thumbs.get(&real) {
                return file(
                    req,
                    &small,
                    Serve {
                        name: "thumb.jpg",
                        ours: false,
                        download: false,
                    },
                );
            }
        } else if qs.has("frame") && kind(name) == "video" {
            let at = qs.get("frame").and_then(|t| t.parse::<f64>().ok());
            let at = at.filter(|t| t.is_finite() && *t >= 0.0);
            return match at.and_then(|t| self.thumbs.frame(&real, t)) {
                Some(jpeg) => send(req, 200, jpeg, "image/jpeg", &[]),
                None => send(req, 404, "no such frame", TEXT_PLAIN, &[]),
            };
        } else if qs.has("vtt") && matches!(e.as_str(), ".srt" | ".vtt") {
            let mut raw = Vec::new();
            return match fs::File::open(&real)
                .and_then(|f| f.take(TEXT_MAX * 4).read_to_end(&mut raw))
            {
                Ok(_) => send(req, 200, to_vtt(&raw), "text/vtt; charset=utf-8", &[]),
                Err(_) => send(req, 403, "cannot read this file", TEXT_PLAIN, &[]),
            };
        }
        file(
            req,
            &real,
            Serve {
                name,
                ours: false,
                download: qs.has("dl"),
            },
        )
    }

    /// Lists the files of a selection (a JSON array of hrefs relative to this folder) and keeps it for `?zip=`.
    fn pick(&self, mut req: Request, path: &str, folder: Option<&String>) {
        // A JSON body cannot be sent from another site without permission
        let json = header(&req, "Content-Type").is_some_and(|t| t.starts_with("application/json"));
        let mut raw = Vec::new();
        let read = req.as_reader().take(PICK_MAX).read_to_end(&mut raw);
        let picks: Vec<String> = match serde_json::from_slice(&raw) {
            Ok(picks) if json && read.is_ok() => picks,
            _ => return send(req, 400, "not a selection", TEXT_PLAIN, &[]),
        };
        let Some(found) = gather(&self.root, path, &picks).filter(|f| !f.is_empty()) else {
            return send(req, 404, "not found", TEXT_PLAIN, &[]);
        };
        let files: Vec<Value> = found
            .iter()
            .map(|(it, href)| json!({"name": it.name, "href": href, "size": it.size}))
            .collect();
        let name = match picks.as_slice() {
            [one] => unquote(one)
                .and_then(|p| p.trim_end_matches('/').rsplit('/').next().map(nfc))
                .unwrap_or_default(),
            _ => folder.map_or(self.title.clone(), |f| nfc(f)),
        };
        let items = found.into_iter().map(|(it, _)| it).collect();
        let id = {
            let mut zips = self.zips.lock().unwrap_or_else(|e| e.into_inner());
            zips.0 += 1;
            let id = zips.0;
            zips.1.push_back((id, format!("{name}.zip"), items));
            if zips.1.len() > ZIPS_MAX {
                zips.1.pop_front();
            }
            id
        };
        let body = json!({"zip": id, "files": files}).to_string();
        send(req, 200, body, "application/json; charset=utf-8", &[])
    }

    /// Takes one piece of a file: `?upload=ID&name=NAME&size=TOTAL&at=START`, or `?upload=ID&cancel`.
    fn upload(&self, mut req: Request, dir: &Path, qs: &Query) {
        let Some(uploads) = &self.uploads else {
            return send(req, 403, "uploads are off", TEXT_PLAIN, &[]);
        };
        // This type cannot be sent from another site without permission
        if header(&req, "Content-Type").as_deref() != Some("application/octet-stream") {
            return send(req, 400, "not an upload", TEXT_PLAIN, &[]);
        }
        let number = |key| qs.get(key).and_then(|v| v.parse().ok());
        let id = qs.get("upload").unwrap_or_default();
        let done = if qs.has("cancel") {
            uploads.cancel(dir, id).map(|()| None)
        } else {
            let (Some(size), Some(at), Some(len)) =
                (number("size"), number("at"), req.body_length())
            else {
                return send(req, 400, "not an upload", TEXT_PLAIN, &[]);
            };
            let name = qs.get("name").unwrap_or_default();
            if name == APP && dir == self.root {
                return send(req, 400, "this name is not allowed", TEXT_PLAIN, &[]);
            }
            let piece = Piece {
                id,
                name,
                at,
                size,
                len: len as u64,
            };
            uploads.add(dir, &piece, req.as_reader())
        };
        match done {
            Ok(name) => {
                if name.is_some() {
                    self.index.expire();
                }
                let body = json!({"name": name}).to_string();
                send(req, 200, body, "application/json; charset=utf-8", &[])
            }
            Err(e) => {
                let (code, msg) = match e.kind() {
                    io::ErrorKind::InvalidInput => (400, e.to_string()),
                    io::ErrorKind::NotFound => (409, "start again".to_string()),
                    io::ErrorKind::StorageFull => (507, "the disk is full".to_string()),
                    io::ErrorKind::PermissionDenied => {
                        (403, "this folder cannot be written to".to_string())
                    }
                    _ => (500, "could not write the file".to_string()),
                };
                send(req, code, msg, TEXT_PLAIN, &[])
            }
        }
    }

    fn zip(&self, req: Request, id: &str) {
        let found = {
            let zips = self.zips.lock().unwrap_or_else(|e| e.into_inner());
            zips.1.iter().find(|z| z.0.to_string() == id).cloned()
        };
        let Some((_, name, items)) = found else {
            return send(req, 404, "select the files again", TEXT_PLAIN, &[]);
        };
        let (body, len) = zip::Zip::new(items);
        let all = headers(&[
            ("Content-Type", "application/zip".to_string()),
            ("Cache-Control", "no-store".to_string()),
            (
                "Content-Disposition",
                format!("attachment; filename*=UTF-8''{}", quote(&name)),
            ),
        ]);
        let res = Response::new(StatusCode(200), all, body, Some(len as usize), None);
        let _ = req.respond(res.with_chunked_threshold(usize::MAX));
    }

    /// Inserts the shared CSS and script and the data (JSON) into the template ui/<name>.
    fn page(&self, name: &str, data: &Value) -> String {
        let blob = data.to_string().replace('<', "\\u003c"); // a </script> inside a file name must not break the page
        let css = self.assets.text("ui/base.css");
        let js = self.assets.text("ui/save.js");
        self.assets
            .text(&format!("ui/{name}"))
            .replace("/*CSS*/", &css)
            .replace("/*JS*/", &js)
            .replace("__DATA__", &blob)
    }
}

const TEXT_PLAIN: &str = "text/plain; charset=utf-8";
const TEXT_HTML: &str = "text/html; charset=utf-8";

fn rows(entries: &[Entry]) -> Vec<Value> {
    entries.iter().map(Entry::json).collect()
}

fn header(req: &Request, name: &'static str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().to_string())
}

fn headers(pairs: &[(&str, String)]) -> Vec<Header> {
    // Values must be ASCII; others are left out
    pairs
        .iter()
        .filter_map(|(k, v)| Header::from_bytes(k.as_bytes(), v.as_bytes()).ok())
        .collect()
}

/// A short reply. Replies of known length always carry Content-Length (never chunked).
fn send(req: Request, code: u16, body: impl Into<Vec<u8>>, ctype: &str, extra: &[(&str, String)]) {
    let mut all = vec![
        ("Content-Type", ctype.to_string()),
        ("Cache-Control", "no-store".to_string()),
    ];
    all.extend(extra.iter().cloned());
    let body: Vec<u8> = body.into();
    let len = body.len();
    let res = Response::new(
        StatusCode(code),
        headers(&all),
        Cursor::new(body),
        Some(len),
        None,
    );
    let _ = req.respond(res.with_chunked_threshold(usize::MAX));
}

fn file(req: Request, real: &Path, how: Serve) {
    let opened = fs::File::open(real).and_then(|f| f.metadata().map(|m| (f, m)));
    let Ok((mut f, st)) = opened else {
        return send(req, 403, "cannot read this file", TEXT_PLAIN, &[]);
    };
    let open = move |start| {
        f.seek(SeekFrom::Start(start))?;
        Ok(Box::new(f) as Box<dyn Read + Send>)
    };
    blob(
        req,
        st.len(),
        st.modified().unwrap_or(UNIX_EPOCH),
        open,
        how,
    )
}

/// Sends file content: Range (only the part needed), 304 (no repeated download), sandbox for the user's HTML.
fn blob(
    req: Request,
    size: u64,
    modified: SystemTime,
    open: impl FnOnce(u64) -> io::Result<Box<dyn Read + Send>>,
    how: Serve,
) {
    let modified = http_date(modified);
    let range = header(&req, "Range");
    if range.is_none() && header(&req, "If-Modified-Since").as_deref() == Some(&modified) {
        let res = Response::new(
            StatusCode(304),
            headers(&[("Last-Modified", modified)]),
            io::empty(),
            Some(0),
            None,
        );
        let _ = req.respond(res);
        return;
    }
    let (code, start, len) = match parse_range(range.as_deref(), size) {
        Range::Bad => {
            return send(
                req,
                416,
                "",
                TEXT_PLAIN,
                &[("Content-Range", format!("bytes */{size}"))],
            )
        }
        Range::Full => (200, 0, size),
        Range::Part(start, end) => (206, start, end - start + 1),
    };
    let ctype = content_type(how.name, how.ours);
    let mut all = vec![
        ("Content-Type", ctype.clone()),
        ("Accept-Ranges", "bytes".to_string()),
        ("Last-Modified", modified),
        ("Cache-Control", "private, no-cache".to_string()),
        ("X-Content-Type-Options", "nosniff".to_string()),
    ];
    if code == 206 {
        all.push((
            "Content-Range",
            format!("bytes {start}-{}/{size}", start + len - 1),
        ));
    }
    if how.download {
        all.push((
            "Content-Disposition",
            format!("attachment; filename*=UTF-8''{}", quote(how.name)),
        ));
    }
    if !how.ours && ACTIVE.contains(&ctype.split(';').next().unwrap_or("")) {
        // Scripts in the user's files must not reach other pages on the same origin
        all.push((
            "Content-Security-Policy",
            "sandbox allow-scripts".to_string(),
        ));
    }
    let Ok(body) = open(start) else {
        return send(req, 403, "cannot read this file", TEXT_PLAIN, &[]);
    };
    let res = Response::new(
        StatusCode(code),
        headers(&all),
        body.take(len),
        Some(len as usize),
        None,
    );
    let _ = req.respond(res.with_chunked_threshold(usize::MAX)); // stops when the client disconnects
}

fn http_date(t: SystemTime) -> String {
    // httpdate accepts only the years 1970 to 9999
    let last = UNIX_EPOCH + Duration::from_secs(253_402_300_799);
    httpdate::fmt_http_date(t.clamp(UNIX_EPOCH, last))
}

/// The part of the URL after `?`.
struct Query(Vec<(String, String)>);

impl Query {
    fn parse(query: &str) -> Query {
        let decode = |s: &str| unquote(&s.replace('+', " ")).unwrap_or_default();
        Query(
            query
                .split('&')
                .filter(|p| !p.is_empty())
                .map(|p| p.split_once('=').unwrap_or((p, "")))
                .map(|(k, v)| (decode(k), decode(v)))
                .collect(),
        )
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}
