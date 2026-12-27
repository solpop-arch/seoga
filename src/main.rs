use std::path::PathBuf;
use std::process::exit;
use std::{env, fs};

use seoga::{Config, Server, PORT, TITLE};

const HELP: &str = "\
Shows one folder in the browser (127.0.0.1 only, no login)

Usage: seoga --root DIR [options]

  --root DIR         folder to show (required)
  --port N           port (default 7792)
  --title NAME       name of the top folder (default Files)
  --allow-host HOST  accept this Host too, for a proxy that passes the outside name through (repeatable)
  --upload           let visitors add files (nothing is changed or deleted; default off)
  --cache DIR        where thumbnails are kept (default: seoga in the user cache folder)
  --assets DIR       read page templates and parts from ui/ and vendor/ in DIR instead of the binary (for UI work)
  -h, --help         show this help
  -V, --version      show the version";

fn home(path: &str) -> PathBuf {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if path == "~" => home,
        None => PathBuf::from(path),
    }
}

fn default_cache() -> PathBuf {
    if cfg!(target_os = "macos") {
        home("~/Library/Caches/seoga")
    } else if let Some(dir) = env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        PathBuf::from(dir).join("seoga")
    } else {
        home("~/.cache/seoga")
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    exit(2)
}

fn main() {
    let mut cfg = Config {
        root: PathBuf::new(),
        port: PORT,
        title: TITLE.to_string(),
        allow: Vec::new(),
        upload: false,
        cache: default_cache(),
        assets: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .unwrap_or_else(|| fail(&format!("{key} needs a value")))
        };
        match key.as_str() {
            "-h" | "--help" => return println!("{HELP}"),
            "-V" | "--version" => return println!("seoga {}", env!("CARGO_PKG_VERSION")),
            "--root" => cfg.root = home(&value()),
            "--port" => {
                cfg.port = value()
                    .parse()
                    .unwrap_or_else(|_| fail("--port must be a number from 0 to 65535"))
            }
            "--title" => cfg.title = value(),
            "--allow-host" => cfg.allow.push(value()),
            "--upload" => cfg.upload = true,
            "--cache" => cfg.cache = home(&value()),
            "--assets" => cfg.assets = Some(home(&value())),
            _ => fail(&format!("unknown option: {arg}\n\n{HELP}")),
        }
    }
    if cfg.root.as_os_str().is_empty() {
        fail(&format!("--root is required\n\n{HELP}"));
    }
    if !fs::metadata(&cfg.root).is_ok_and(|m| m.is_dir()) {
        fail(&format!("no such folder: {}", cfg.root.display()));
    }
    let port = cfg.port;
    match Server::bind(cfg) {
        Ok(server) => server.run(),
        Err(e) => fail(&format!("cannot listen on 127.0.0.1:{port}: {e}")),
    }
}
