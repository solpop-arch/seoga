//! Starts the real server and checks the reply of each URL.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use seoga::text::quote as q;
use seoga::{Config, Server};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

struct Fixture {
    root: PathBuf,
    port: u16,
}

/// Tests share one folder, so they run one at a time.
fn fixture() -> (&'static Fixture, MutexGuard<'static, ()>) {
    static ONE: OnceLock<Fixture> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    (ONE.get_or_init(build), turn)
}

fn build() -> Fixture {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("web");
    let _ = fs::remove_dir_all(&base);
    let root = base.join("data");
    let cp949 = encoding_rs::EUC_KR
        .encode("현금흐름 cashflow")
        .0
        .into_owned();
    let nfd: String = "분해형.txt".nfd().collect();
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.txt", b"0123456789".to_vec()),
        ("p.html", b"<script>1</script>".to_vec()),
        ("document 1.pdf", b"%PDF-1.4 test".to_vec()),
        ("lectures/part2.mp4", b"v2".to_vec()),
        ("lectures/part10.mp4", b"v10".to_vec()),
        (
            "lectures/memo.txt",
            "first line\nValuation means to Discount every cashflow\nend".into(),
        ),
        (
            "lectures/part2.srt",
            b"1\r\n00:00:01,000 --> 00:00:02,500\r\nhello\r\n".to_vec(),
        ),
        (
            "lectures/material/summary.md",
            "# Summary\n\ncashflow rates".into(),
        ),
        ("lectures/material/legacy.txt", cp949),
        (
            "lectures/material/data.json",
            br#"{"k": "discount"}"#.to_vec(),
        ),
        ("lectures/material/slides part2.pdf", b"%PDF".to_vec()),
        (".hidden/s.txt", b"secret".to_vec()),
        ("env/pyvenv.cfg", Vec::new()),
        ("env/lib/lectures.py", Vec::new()),
        (&nfd, b"nfd".to_vec()),
    ];
    for (rel, body) in &files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    fs::write(base.join("outside.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(base.join("outside.txt"), root.join("link.txt")).unwrap();
    let server = Server::bind(Config {
        root: root.clone(),
        port: 0,
        title: "Library".into(),
        allow: vec!["Files.Example.ts.net".into()],
        upload: true,
        cache: base.join("cache"),
        assets: None,
    })
    .unwrap();
    let port = server.port();
    std::thread::spawn(move || server.run());
    Fixture {
        root: fs::canonicalize(root).unwrap(),
        port,
    }
}

struct Res {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Res {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

impl Fixture {
    fn request(
        &self,
        method: &str,
        path: &str,
        host: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Res {
        self.exchange(method, path, host, headers, b"")
    }

    fn exchange(
        &self,
        method: &str,
        path: &str,
        host: Option<&str>,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Res {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let host = host.map_or(format!("localhost:{}", self.port), String::from);
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        for (k, v) in headers {
            head += &format!("{k}: {v}\r\n");
        }
        s.write_all((head + "\r\n").as_bytes()).unwrap();
        s.write_all(body).unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let cut = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("the header does not end");
        let head = String::from_utf8_lossy(&raw[..cut]).into_owned();
        let mut lines = head.split("\r\n");
        let status = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        let res = Res {
            status,
            headers,
            body: raw[cut + 4..].to_vec(),
        };
        assert_eq!(
            res.header("Transfer-Encoding"),
            None,
            "replies of known length are never chunked"
        );
        res
    }

    fn pick(&self, folder: &str, picks: &Value, ctype: &str) -> Res {
        let body = picks.to_string();
        let len = body.len().to_string();
        let path = format!("{folder}?pick");
        let headers = [("Content-Type", ctype), ("Content-Length", &len)];
        self.exchange("POST", &path, None, &headers, body.as_bytes())
    }

    fn get(&self, path: &str) -> Res {
        self.request("GET", path, None, &[])
    }

    /// The JSON inserted into the page.
    fn data(&self, path: &str) -> Value {
        let res = self.get(path);
        assert_eq!(res.status, 200, "{path}");
        let page = res.text();
        let from = page.find("const D = ").expect("no data in the page") + "const D = ".len();
        let to = from + page[from..].find(";\n").unwrap();
        serde_json::from_str(&page[from..to]).unwrap()
    }

    fn entries(&self, path: &str) -> Vec<Value> {
        self.get(path).json()["entries"].as_array().unwrap().clone()
    }

    fn names(&self, path: &str) -> Vec<String> {
        names(&self.entries(path))
    }
}

fn names(entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect()
}

fn listed(data: &Value) -> Vec<String> {
    names(data["entries"].as_array().unwrap())
}

#[test]
fn listing() {
    let (f, _turn) = fixture();
    let d = f.data("/");
    let all = listed(&d);
    assert_eq!(all[..2], ["env", "lectures"]); // folders first
    assert!(all.contains(&"분해형.txt".to_string())); // names in NFC
    assert!(!all.contains(&".hidden".to_string()) && !all.contains(&"link.txt".to_string()));
    let by = |name: &str| {
        d["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(by("lectures")["href"], format!("{}/", q("lectures")));
    assert_eq!(
        (
            by("document 1.pdf")["kind"].as_str(),
            by("document 1.pdf")["size"].as_u64()
        ),
        (Some("pdf"), Some(13))
    );
    assert_eq!(f.data("/")["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        f.data(&format!("/{}/", q("lectures")))["crumbs"],
        serde_json::json!(["lectures"])
    );
    assert_eq!(
        (
            d["title"].as_str(),
            f.data("/a.txt?view")["parent"].as_str()
        ),
        (Some("Library"), Some("Library"))
    ); // --title
       // the href of a name shown in NFC opens the real file
    assert_eq!(
        f.get(&format!("/{}", by("분해형.txt")["href"].as_str().unwrap()))
            .body,
        b"nfd"
    );
}

#[test]
fn natural_order() {
    let (f, _turn) = fixture();
    assert_eq!(
        listed(&f.data(&format!("/{}/", q("lectures")))),
        [
            "material",
            "memo.txt",
            "part2.mp4",
            "part2.srt",
            "part10.mp4"
        ]
    );
}

#[test]
fn dir_without_slash_redirects() {
    let (f, _turn) = fixture();
    let res = f.get(&format!("/{}?q=x", q("lectures")));
    assert_eq!(
        (res.status, res.header("Location")),
        (301, Some(format!("/{}/?q=x", q("lectures")).as_str()))
    );
}

#[test]
fn search() {
    let (f, _turn) = fixture();
    let res = f.get(&format!("/?json=1&q={}", q("part2")));
    assert_eq!(
        res.header("Content-Type"),
        Some("application/json; charset=utf-8")
    );
    let found = res.json();
    let got: Vec<(&str, &str)> = found["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap(), e["where"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("part2.mp4", "lectures"),
            ("part2.srt", "lectures"),
            ("slides part2.pdf", "lectures/material")
        ]
    );
    assert_eq!(
        found["entries"][2]["href"],
        q("lectures/material/slides part2.pdf")
    );
    assert_eq!(found["truncated"], false);
    // Every term must match, folder names count, and virtual environments are skipped
    let find = |word: &str, at: &str| f.names(&format!("{at}?json=1&q={}", q(word)));
    assert_eq!(find("lectures pdf", "/"), ["slides part2.pdf"]);
    assert!(!find("lectures", "/").contains(&"lectures.py".to_string()));
    assert_eq!(find("분해형", "/"), ["분해형.txt"]);
    assert_eq!(
        find("slides", &format!("/{}/", q("lectures"))),
        ["slides part2.pdf"]
    );
    assert!(
        find("secret", "/").is_empty() && find("link", "/").is_empty() && find(" ", "/").is_empty()
    );
}

#[test]
fn content_search() {
    let (f, _turn) = fixture();
    let grep = |word: &str, at: &str| f.entries(&format!("{at}?json=1&text=1&q={}", q(word)));
    let found = grep("cashflow", "/");
    let mut got = names(&found);
    got.sort();
    assert_eq!(got, ["legacy.txt", "memo.txt", "summary.md"]); // reads the legacy encoding too
    let memo = found.iter().find(|e| e["name"] == "memo.txt").unwrap();
    assert_eq!(
        (
            memo["where"].as_str(),
            memo["count"].as_u64(),
            memo["snip"].as_str()
        ),
        (
            Some("lectures"),
            Some(1),
            Some("Valuation means to Discount every cashflow")
        )
    );
    assert_eq!(names(&grep("discount valuation", "/")), ["memo.txt"]); // any case, every term
    assert_eq!(
        names(&grep(
            "cashflow rates",
            &format!("/{}/", q("lectures/material"))
        )),
        ["summary.md"]
    );
    // json and hidden files are not searched, nor are single characters
    assert!(
        grep("discount nosuchword", "/").is_empty()
            && grep("c", "/").is_empty()
            && grep("secret", "/").is_empty()
    );
}

#[test]
fn recent() {
    let (f, _turn) = fixture();
    let late = UNIX_EPOCH + Duration::from_secs(2_000_000_000);
    fs::File::options()
        .write(true)
        .open(f.root.join("lectures/material/summary.md"))
        .unwrap()
        .set_modified(late)
        .unwrap();
    std::thread::sleep(Duration::from_millis(2100)); // the list may be up to 2 seconds old
    assert_eq!(f.entries("/?json=1&recent=3").len(), 3);
    let all = f.entries("/?json=1&recent=50");
    let got = names(&all);
    for gone in ["data.json", "part2.srt", "lectures.py"] {
        assert!(!got.contains(&gone.to_string()), "{gone}"); // no data files, subtitles or virtual environments
    }
    assert!(got.contains(&"document 1.pdf".to_string()));
    assert_eq!(got[0], "summary.md");
    let times: Vec<i64> = all.iter().map(|e| e["mtime"].as_i64().unwrap()).collect();
    assert!(times.is_sorted_by(|a, b| a >= b)); // newest first, whatever the folder
    let below = |e: &&Value| e["where"].as_str().unwrap().starts_with("lectures");
    assert_eq!(all.iter().filter(below).count(), 6); // no limit per folder
}

#[test]
fn viewer() {
    let (f, _turn) = fixture();
    let d = f.data(&format!("/{}?view", q("lectures/part10.mp4")));
    assert_eq!(
        (
            d["name"].as_str(),
            d["kind"].as_str(),
            d["parent"].as_str(),
            d["href"].as_str()
        ),
        (
            Some("part10.mp4"),
            Some("video"),
            Some("lectures"),
            Some(q("part10.mp4").as_str())
        )
    );
    assert_eq!(
        names(d["near"].as_array().unwrap()),
        ["memo.txt", "part2.mp4", "part2.srt", "part10.mp4"]
    );
    assert_eq!(d["sub"], ""); // no subtitle of the same name, and two videos
    assert_eq!(
        f.data(&format!("/{}?view", q("lectures/part2.mp4")))["sub"],
        q("part2.srt")
    );
    let res = f.get(&format!("/{}?vtt", q("lectures/part2.srt")));
    assert_eq!(res.header("Content-Type"), Some("text/vtt; charset=utf-8"));
    assert_eq!(
        res.text(),
        "WEBVTT\n\n1\n00:00:01.000 --> 00:00:02.500\nhello\n"
    );
    let d = f.data(&format!("/{}?view", q("lectures/material/summary.md")));
    assert_eq!(
        (
            d["kind"].as_str(),
            d["md"].as_bool(),
            d["prose"].as_bool(),
            d["size"].as_u64()
        ),
        (Some("text"), Some(true), Some(true), Some(25))
    );
    let d = f.data(&format!("/{}?view", q("lectures/material/data.json")));
    assert_eq!(
        (d["kind"].as_str(), d["md"].as_bool(), d["prose"].as_bool()),
        (Some("text"), Some(false), Some(false))
    );
    assert_eq!(f.get("/p.html?view").body, b"<script>1</script>"); // types without a viewer are sent as they are
}

#[test]
fn app_parts() {
    let (f, _turn) = fixture();
    let res = f.get("/_app/pdfjs/web/viewer.html");
    assert_eq!(
        (res.status, res.header("Content-Type")),
        (200, Some("text/html; charset=utf-8"))
    );
    assert_eq!(res.header("Content-Security-Policy"), None);
    assert!(res.body.len() > 1000);
    let res = f.request("HEAD", "/_app/pdfjs/build/pdf.mjs", None, &[]);
    assert_eq!(
        (res.header("Content-Type"), res.body.len()),
        (Some("text/javascript; charset=utf-8"), 0)
    );
    let again = f.request(
        "GET",
        "/_app/pdfjs/build/pdf.mjs",
        None,
        &[("If-Modified-Since", res.header("Last-Modified").unwrap())],
    );
    assert_eq!(again.status, 304); // large parts are not downloaded again on every visit
    let res = f.request(
        "GET",
        "/_app/pdfjs/build/pdf.mjs",
        None,
        &[("Range", "bytes=0-9")],
    );
    assert_eq!((res.status, res.body.len()), (206, 10));
    assert_eq!(
        f.request("HEAD", "/_app/pdfjs/web/viewer.css", None, &[])
            .header("Content-Type"),
        Some("text/css; charset=utf-8")
    );
    for outside in [
        "/_app/../Cargo.toml",
        "/_app/%2e%2e/Cargo.toml",
        "/_app/pdfjs/",
        "/_app/nothing.js",
    ] {
        assert_eq!(f.get(outside).status, 404, "{outside}");
    }
    assert_eq!(
        f.data(&format!(
            "/{}?view",
            q("lectures/material/slides part2.pdf")
        ))["app"],
        "../../_app/"
    );
}

/// An uncompressed PNG of random dots, larger than the thumbnail threshold.
fn noisy_png(side: u32) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |c, b| {
            (0..8).fold(c ^ *b as u32, |c, _| {
                if c & 1 == 1 {
                    (c >> 1) ^ 0xedb8_8320
                } else {
                    c >> 1
                }
            })
        })
    }
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let body = [kind.as_slice(), data].concat();
        [
            (data.len() as u32).to_be_bytes().as_slice(),
            &body,
            &crc(&body).to_be_bytes(),
        ]
        .concat()
    }
    let (mut raw, mut seed) = (Vec::new(), 1u32);
    for _ in 0..side {
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        raw.extend(std::iter::once(0).chain((0..side * 3).map(|_| noise()))); // filter type 0 for each row, then dots
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        let len = block.len() as u16;
        zlib.push((i + 1 == blocks.len()) as u8);
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend(*block);
    }
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), x| {
        ((a + *x as u32) % 65_521, (b + a + *x as u32) % 65_521)
    });
    zlib.extend(((b << 16) | a).to_be_bytes());
    let ihdr = [
        side.to_be_bytes().as_slice(),
        &side.to_be_bytes(),
        &[8, 2, 0, 0, 0],
    ]
    .concat();
    [
        b"\x89PNG\r\n\x1a\n".as_slice(),
        &chunk(b"IHDR", &ihdr),
        &chunk(b"IDAT", &zlib),
        &chunk(b"IEND", &[]),
    ]
    .concat()
}

#[test]
fn thumbnail() {
    let (f, _turn) = fixture();
    let png = noisy_png(320);
    fs::write(f.root.join("big.png"), &png).unwrap();
    fs::write(f.root.join("small.png"), &png[..100]).unwrap();
    let small = f.get(&format!("/{}?thumb", q("small.png"))); // small images are sent as they are
    assert_eq!(
        (small.header("Content-Type"), small.body.as_slice()),
        (Some("image/png"), &png[..100])
    );
    assert_eq!(f.get("/a.txt?thumb").body, b"0123456789");
    let big = f.get(&format!("/{}?thumb", q("big.png")));
    if Path::new(seoga::SIPS).exists() {
        assert_eq!(
            (big.status, big.header("Content-Type"), &big.body[..2]),
            (200, Some("image/jpeg"), b"\xff\xd8".as_slice())
        );
        assert!(big.body.len() < png.len());
        assert_eq!(f.get(&format!("/{}?thumb", q("big.png"))).body, big.body);
    // the stored one is reused
    } else {
        assert_eq!(
            (big.header("Content-Type"), big.body.len()),
            (Some("image/png"), png.len())
        ); // the original when there is no converter
    }
    fs::remove_file(f.root.join("big.png")).unwrap();
    fs::remove_file(f.root.join("small.png")).unwrap();
}

#[test]
fn file() {
    let (f, _turn) = fixture();
    let path = format!("/{}", q("document 1.pdf"));
    let res = f.get(&path);
    assert_eq!(
        (res.header("Content-Type"), res.body.as_slice()),
        (Some("application/pdf"), b"%PDF-1.4 test".as_slice())
    );
    assert_eq!(res.header("Content-Disposition"), None); // opens in place instead of downloading
    let again = f.request(
        "GET",
        &path,
        None,
        &[("If-Modified-Since", res.header("Last-Modified").unwrap())],
    );
    assert_eq!((again.status, again.body.len()), (304, 0));
    assert!(f
        .get(&format!("{path}?dl"))
        .header("Content-Disposition")
        .unwrap()
        .contains("attachment"));
    let head = f.request("HEAD", "/a.txt", None, &[]);
    assert_eq!(
        (head.status, head.header("Content-Length"), head.body.len()),
        (200, Some("10"), 0)
    );
    assert_eq!(f.request("POST", "/a.txt", None, &[]).status, 405);
}

#[test]
fn range() {
    let (f, _turn) = fixture();
    let part = |range: &str| f.request("GET", "/a.txt", None, &[("Range", range)]);
    let res = part("bytes=2-5");
    assert_eq!(
        (res.status, res.body.as_slice(), res.header("Content-Range")),
        (206, b"2345".as_slice(), Some("bytes 2-5/10"))
    );
    assert_eq!(
        (part("bytes=-3").status, part("bytes=-3").body.as_slice()),
        (206, b"789".as_slice())
    );
    assert_eq!(
        (part("bytes=8-").status, part("bytes=8-").body.as_slice()),
        (206, b"89".as_slice())
    );
    assert_eq!(
        (
            part("bytes=50-").status,
            part("bytes=50-").header("Content-Range")
        ),
        (416, Some("bytes */10"))
    );
}

#[test]
fn blocks_hidden_escape_and_foreign_host() {
    let (f, _turn) = fixture();
    for gone in [
        "/.hidden/s.txt",
        "/../outside.txt",
        "/%2e%2e/outside.txt",
        "/link.txt",
        "/nothing",
    ] {
        assert_eq!(f.get(gone).status, 404, "{gone}");
    }
    assert_eq!(
        f.request("GET", "/a.txt", Some("evil.example"), &[]).status,
        403
    );
    assert_eq!(
        f.request("GET", "/a.txt", Some("files.example.ts.net"), &[])
            .status,
        200
    ); // added with --allow-host
}

#[test]
fn html_is_sandboxed() {
    let (f, _turn) = fixture();
    assert_eq!(
        f.get("/p.html").header("Content-Security-Policy"),
        Some("sandbox allow-scripts")
    );
    assert_eq!(f.get("/a.txt").header("Content-Security-Policy"), None);
    assert_eq!(
        f.get("/a.txt").header("X-Content-Type-Options"),
        Some("nosniff")
    );
}

#[test]
fn data_cannot_break_out_of_script() {
    let (f, _turn) = fixture();
    let path = f.root.join("x<script>.txt");
    fs::write(&path, "").unwrap();
    let page = f.get("/").text();
    let safe =
        !page.contains("x<script>") && listed(&f.data("/")).contains(&"x<script>.txt".to_string());
    fs::remove_file(path).unwrap();
    assert!(safe);
}

#[test]
fn video_frame() {
    let (f, _turn) = fixture();
    let Some(ffmpeg) = seoga::ffmpeg() else {
        return;
    };
    let clip = f.root.join("clip.mp4");
    let made = std::process::Command::new(ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .args(["testsrc=size=640x360:rate=5:duration=4", "-y"])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(f.data("/clip.mp4?view")["frames"], true);
    let (a, b) = (f.get("/clip.mp4?frame=1"), f.get("/clip.mp4?frame=3.0"));
    assert_eq!(
        (a.status, a.header("Content-Type")),
        (200, Some("image/jpeg"))
    );
    assert!(a.body.starts_with(b"\xff\xd8") && a.body != b.body);
    for bad in ["99", "-1", "x", "nan", "inf"] {
        assert_eq!(
            f.get(&format!("/clip.mp4?frame={bad}")).status,
            404,
            "{bad}"
        );
    }
    fs::remove_file(clip).unwrap();
}

#[test]
fn selection_and_zip() {
    let (f, _turn) = fixture();
    let json = "application/json";
    let picks = serde_json::json!([
        "lectures/",
        q("document 1.pdf"),
        "lectures/memo.txt",
        "lectures/material/legacy.txt"
    ]);
    let res = f.pick("/", &picks, json);
    assert_eq!(res.status, 200);
    let got = res.json();
    let files = got["files"].as_array().unwrap();
    let all = names(files);
    for want in [
        "document 1.pdf",
        "memo.txt",
        "legacy.txt",
        "lectures/memo.txt",
        "lectures/material/slides part2.pdf",
    ] {
        assert!(all.contains(&want.to_string()), "{want}: {all:?}");
    }
    assert!(!all.iter().any(|n| n.contains("/."))); // no hidden files
    for file in files {
        let direct = f.get(&format!("/{}", file["href"].as_str().unwrap()));
        assert_eq!(Some(direct.body.len() as u64), file["size"].as_u64());
    }

    let zip = f.get(&format!("/?zip={}", got["zip"]));
    assert_eq!(
        (zip.status, zip.header("Content-Type")),
        (200, Some("application/zip"))
    );
    let len = zip.body.len().to_string();
    assert_eq!(zip.header("Content-Length"), Some(len.as_str()));
    let dir = f.root.parent().unwrap().join("unzipped");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.zip"), &zip.body).unwrap();
    let done = std::process::Command::new("unzip")
        .args(["-q", "a.zip"])
        .current_dir(&dir)
        .status();
    if done.is_ok_and(|s| s.success()) {
        for file in files {
            let direct = f.get(&format!("/{}", file["href"].as_str().unwrap()));
            let name = file["name"].as_str().unwrap();
            assert!(fs::read(dir.join(name)).unwrap() == direct.body, "{name}");
        }
    }

    // the same name from two folders, and the name of a single folder's archive
    let twice = serde_json::json!(["lectures/memo.txt", "lectures/memo.txt"]);
    let got = f.pick("/", &twice, json).json();
    assert_eq!(
        names(got["files"].as_array().unwrap()),
        ["memo (1).txt", "memo.txt"]
    );
    let got = f.pick("/", &serde_json::json!(["lectures/"]), json).json();
    let zip = f.get(&format!("/?zip={}", got["zip"]));
    assert_eq!(
        zip.header("Content-Disposition"),
        Some("attachment; filename*=UTF-8''lectures.zip")
    );

    for bad in [
        "../",
        ".hidden",
        "nothing.txt",
        "",
        "lectures/%2e%2e/%2e%2e/",
    ] {
        let res = f.pick("/lectures/", &serde_json::json!([bad]), json);
        assert_eq!(res.status, 404, "{bad}");
    }
    assert_eq!(f.pick("/", &twice, "text/plain").status, 400); // what another site could send
    assert_eq!(f.pick("/", &serde_json::json!({"a": 1}), json).status, 400);
    assert_eq!(f.get("/?zip=999").status, 404);
}

#[test]
fn upload() {
    let (f, _turn) = fixture();
    let dir = f.root.join("inbox");
    fs::create_dir_all(&dir).unwrap();
    let send = |query: &str, body: &[u8], ctype: &str| {
        let len = body.len().to_string();
        let headers = [("Content-Type", ctype), ("Content-Length", len.as_str())];
        f.exchange("POST", &format!("/inbox/?{query}"), None, &headers, body)
    };
    let bytes = "application/octet-stream";
    let photo = q("사진 1.txt");

    // in pieces; the unfinished file is not listed, and a repeated piece does no harm
    let at = |n: u32| format!("upload=aaaaaaaa1&name={photo}&size=10&at={n}");
    assert!(send(&at(0), b"hello", bytes).json()["name"].is_null());
    assert!(f.entries("/inbox/?json=1").is_empty());
    assert_eq!(send(&at(7), b"rld", bytes).status, 400); // a gap
    assert!(send(&at(0), b"hello", bytes).json()["name"].is_null());
    assert_eq!(send(&at(5), b"world", bytes).json()["name"], "사진 1.txt");
    assert_eq!(send(&at(5), b"world", bytes).json()["name"], "사진 1.txt"); // the reply was lost
    assert_eq!(fs::read(dir.join("사진 1.txt")).unwrap(), b"helloworld");
    assert_eq!(f.names("/inbox/?json=1"), ["사진 1.txt"]);
    // the new file is in "Recent" at once, and a deleted one is gone at once
    assert_eq!(f.entries("/inbox/?json=1&recent=12").len(), 1);

    // never overwrites
    let again = format!("upload=aaaaaaaa2&name={photo}&size=3&at=0");
    assert_eq!(send(&again, b"new", bytes).json()["name"], "사진 1 (1).txt");
    assert_eq!(fs::read(dir.join("사진 1.txt")).unwrap(), b"helloworld");
    let empty = send("upload=aaaaaaaa3&name=empty.bin&size=0&at=0", b"", bytes);
    assert_eq!(empty.json()["name"], "empty.bin");
    // unknown types are recent files too, data files only on request
    for (id, name) in [("aaaaaaab1", "drawing.xyz"), ("aaaaaaab2", "data.json")] {
        let query = format!("upload={id}&name={name}&size=1&at=0");
        assert_eq!(send(&query, b"x", bytes).status, 200);
    }
    let recent = f.names("/inbox/?json=1&recent=60");
    assert!(recent.contains(&"drawing.xyz".to_string()));
    assert!(!recent.contains(&"data.json".to_string()));
    assert!(f
        .names("/inbox/?json=1&recent=60&all=1")
        .contains(&"data.json".to_string()));
    for name in ["drawing.xyz", "data.json", "empty.bin"] {
        fs::remove_file(dir.join(name)).unwrap();
    }
    fs::remove_file(dir.join("사진 1 (1).txt")).unwrap();
    assert_eq!(f.entries("/inbox/?json=1&recent=12").len(), 1);
    let search = format!("/inbox/?json=1&q={}", q("사진"));
    assert_eq!(f.entries(&search).len(), 1);

    // cancelling removes what was sent
    let half = "upload=aaaaaaaa4&name=half.txt&size=10&at=0";
    assert_eq!(send(half, b"half", bytes).status, 200);
    assert_eq!(send("upload=aaaaaaaa4&cancel", b"", bytes).status, 200);
    let left = fs::read_dir(&dir).unwrap().flatten();
    assert!(!left
        .into_iter()
        .any(|e| e.file_name().to_string_lossy().starts_with('.')));

    for name in ["", ".hidden", "../up.txt", "a/b.txt", "a\\b.txt", "a\nb"] {
        let query = format!(
            "upload=aaaaaaaa5&name={}&size=1&at=0",
            q(name).replace('/', "%2F")
        );
        assert_eq!(send(&query, b"x", bytes).status, 400, "{name:?}");
    }
    assert_eq!(
        send("upload=../x&name=a.txt&size=1&at=0", b"x", bytes).status,
        400
    );
    assert_eq!(
        send("upload=aaaaaaaa6&name=a.txt&size=1&at=0", b"xy", bytes).status,
        400
    );
    assert_eq!(
        send(
            "upload=aaaaaaaa6&name=a.txt&size=1&at=0",
            b"x",
            "text/plain"
        )
        .status,
        400
    );
    for path in ["/.hidden/", "/nothing/", "/a.txt/"] {
        let headers = [("Content-Type", bytes), ("Content-Length", "1")];
        let path = format!("{path}?upload=aaaaaaaa7&name=a.txt&size=1&at=0");
        assert_eq!(
            f.exchange("POST", &path, None, &headers, b"x").status,
            404,
            "{path}"
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn uploads_are_off_by_default() {
    let (f, _turn) = fixture();
    let server = Server::bind(Config {
        root: f.root.join("lectures"),
        port: 0,
        title: "Closed".into(),
        allow: vec![],
        upload: false,
        cache: f.root.parent().unwrap().join("cache"),
        assets: None,
    })
    .unwrap();
    let closed = Fixture {
        root: f.root.join("lectures"),
        port: server.port(),
    };
    std::thread::spawn(move || server.run());
    let headers = [
        ("Content-Type", "application/octet-stream"),
        ("Content-Length", "1"),
    ];
    let path = "/?upload=aaaaaaaa1&name=a.txt&size=1&at=0";
    assert_eq!(
        closed.exchange("POST", path, None, &headers, b"x").status,
        403
    );
    assert!(!closed.root.join("a.txt").exists());
}

#[test]
fn root_is_required() {
    for args in [&[][..], &["--root="], &["--upload"]] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_seoga"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).starts_with("--root is required"));
    }
}
