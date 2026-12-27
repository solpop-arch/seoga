//! Looking at files under the root: resolving URLs, listings, subtitles, thumbnails.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::text::{ext, fold, kind, natural_cmp, nfc, quote, unquote, Natural};
use crate::zip::Item;

/// URL prefix of the page parts (`/_app/…`). A folder of the same name directly under the root is shadowed.
pub const APP: &str = "_app";
const THUMB_PX: u32 = 360; // longest side of a grid thumbnail
const FRAME_PX: u32 = 480; // width of a video preview
const THUMB_MIN: u64 = 80_000; // smaller images are served as they are
pub const SIPS: &str = "/usr/bin/sips"; // image converter that ships with macOS

/// One row of a listing.
pub struct Entry {
    pub name: String,
    pub href: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
    pub kind: &'static str,
    pub place: Option<String>, // folder of the file, in search results
    pub count: Option<usize>,
    pub snip: Option<String>,
}

impl Entry {
    pub fn json(&self) -> Value {
        let mut v = json!({"name": self.name, "href": self.href, "dir": self.dir, "size": self.size,
                           "mtime": self.mtime, "kind": self.kind});
        if let Some(place) = &self.place {
            v["where"] = json!(place);
        }
        if let Some(count) = self.count {
            v["count"] = json!(count);
        }
        if let Some(snip) = &self.snip {
            v["snip"] = json!(snip);
        }
        v
    }
}

pub fn secs(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn nanos(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

/// Whether the real location, links followed, is inside the root.
pub fn inside(root: &Path, path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|p| p.starts_with(root))
}

/// Maps a URL path to a real path inside the root. None if hidden, outside the root, or missing.
pub fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = unquote(url_path)?;
    let mut path = root.to_path_buf();
    for part in decoded.split('/').filter(|p| !p.is_empty()) {
        if part.starts_with('.') || part.contains('\0') || part.contains('\\') {
            return None;
        }
        path.push(part);
    }
    fs::canonicalize(path).ok().filter(|p| p.starts_with(root))
}

/// The files behind a selection. `picks` are URL paths relative to the URL path `base`; folders bring everything
/// below them except hidden entries and links. Returns (archive path, href relative to `base`) with each file.
pub fn gather(root: &Path, base: &str, picks: &[String]) -> Option<Vec<(Item, String)>> {
    let (mut out, mut used) = (Vec::new(), HashSet::new());
    for pick in picks {
        let real = resolve(root, &format!("{base}/{pick}"))?;
        let name = nfc(unquote(pick)?.trim_end_matches('/').rsplit('/').next()?);
        if name.is_empty() {
            return None;
        }
        // the same name can be picked from several folders
        let (stem, end) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name.as_str(), ""),
        };
        let mut top = name.clone();
        let mut n = 0;
        while !used.insert(fold(&top)) {
            n += 1;
            top = format!("{stem} ({n}){end}");
        }
        let mut stack = vec![(real, top, pick.trim_end_matches('/').to_string())];
        while let Some((path, name, href)) = stack.pop() {
            let st = fs::metadata(&path).ok()?;
            if !st.is_dir() {
                let mtime = st.modified().map_or(0, secs);
                let size = st.len();
                out.push((
                    Item {
                        path,
                        name,
                        size,
                        mtime,
                    },
                    href,
                ));
                continue;
            }
            for e in fs::read_dir(&path).ok()?.flatten() {
                let (Ok(child), Ok(kind)) = (e.file_name().into_string(), e.file_type()) else {
                    continue;
                };
                if child.starts_with('.') || !(kind.is_dir() || kind.is_file()) {
                    continue;
                }
                stack.push((
                    e.path(),
                    format!("{name}/{}", nfc(&child)),
                    format!("{href}/{}", quote(&child)),
                ));
            }
        }
    }
    out.sort_by(|a, b| natural_cmp(&a.0.name, &b.0.name));
    Some(out)
}

/// None for hidden entries, broken links, and links that point outside the root.
pub fn entry(root: &Path, path: &Path, href: &str) -> Option<Entry> {
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.') || (name == APP && path.parent() == Some(root)) || !inside(root, path)
    {
        return None;
    }
    let st = fs::metadata(path).ok()?;
    let dir = st.is_dir();
    Some(Entry {
        name: nfc(name),
        href: quote(href) + if dir { "/" } else { "" },
        dir,
        size: if dir { 0 } else { st.len() },
        mtime: st.modified().map_or(0, secs),
        kind: if dir { "" } else { kind(name) },
        place: None,
        count: None,
        snip: None,
    })
}

/// Folders first, names in natural order.
pub fn list_dir(root: &Path, real: &Path) -> Vec<Entry> {
    let mut out: Vec<Entry> = fs::read_dir(real)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            entry(root, &e.path(), name.to_str()?)
        })
        .collect();
    out.sort_by_cached_key(|e| (!e.dir, Natural(fold(&e.name))));
    out
}

/// Name of the subtitle file next to a video: an srt/vtt with the same stem, or the only one in a folder with a single video.
pub fn subtitle(real: &Path) -> String {
    let stem = |n: &str| {
        n.rfind('.')
            .filter(|i| *i > 0)
            .map_or(n, |i| &n[..i])
            .to_string()
    };
    let (Some(folder), Some(name)) = (real.parent(), real.file_name().and_then(|n| n.to_str()))
    else {
        return String::new();
    };
    let names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    let subs: Vec<&String> = names
        .iter()
        .filter(|n| matches!(ext(n).as_str(), ".srt" | ".vtt"))
        .collect();
    if let Some(same) = subs.iter().filter(|n| stem(n) == stem(name)).max() {
        return same.to_string();
    }
    let alone = subs.len() == 1 && names.iter().filter(|n| kind(n) == "video").count() == 1;
    if alone {
        subs[0].clone()
    } else {
        String::new()
    }
}

/// Makes grid thumbnails (kept) and video previews (not kept).
pub struct Thumbs {
    dir: PathBuf,
    free: Mutex<usize>, // converters that may still start
    wake: Condvar,
    seq: AtomicU64,
    ffmpeg: Option<PathBuf>,
}

impl Thumbs {
    pub fn new(dir: PathBuf) -> Thumbs {
        Thumbs {
            dir,
            free: Mutex::new(4),
            wake: Condvar::new(),
            seq: AtomicU64::new(0),
            ffmpeg: ffmpeg(),
        }
    }

    /// Path of the small JPEG. None if the image is small or conversion fails: the original is sent instead.
    pub fn get(&self, real: &Path) -> Option<PathBuf> {
        let st = fs::metadata(real).ok()?;
        if st.len() < THUMB_MIN || !Path::new(SIPS).exists() {
            return None;
        }
        let stamp = format!(
            "{}|{}|{}",
            real.display(),
            st.modified().map_or(0, nanos),
            st.len()
        );
        let key = format!("{:016x}", fnv1a(stamp.as_bytes()));
        let out = self.dir.join(&key[..2]).join(format!("{key}.jpg"));
        if out.exists() {
            return Some(out);
        }
        self.enter();
        let made = out.exists() || self.make(real, &out); // another request may have made it while we waited
        self.leave();
        made.then_some(out)
    }

    /// A JPEG of the video at `at` seconds. None without ffmpeg, past the end, or on failure. Not kept.
    pub fn frame(&self, real: &Path, at: f64) -> Option<Vec<u8>> {
        let mut cmd = Command::new(self.ffmpeg.as_ref()?);
        let tmp = self.temp(&self.dir.join("frame"));
        fs::create_dir_all(&self.dir).ok()?;
        cmd.args(["-v", "error", "-nostdin", "-protocol_whitelist", "file"])
            .args(["-ss", &format!("{at:.1}"), "-i"])
            .arg(real)
            .args(["-frames:v", "1", "-vf", &format!("scale={FRAME_PX}:-2")])
            .args(["-q:v", "5", "-y"])
            .arg(&tmp);
        self.enter();
        let ok = finish(cmd);
        self.leave();
        let jpeg = fs::read(&tmp).ok().filter(|b| ok && !b.is_empty());
        let _ = fs::remove_file(&tmp);
        jpeg
    }

    pub fn has_frames(&self) -> bool {
        self.ffmpeg.is_some()
    }

    fn temp(&self, out: &Path) -> PathBuf {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        out.with_extension(format!("{}.{n}.tmp.jpg", std::process::id()))
    }

    fn make(&self, real: &Path, out: &Path) -> bool {
        if out.parent().is_none_or(|p| fs::create_dir_all(p).is_err()) {
            return false;
        }
        let tmp = self.temp(out);
        let mut cmd = Command::new(SIPS);
        cmd.args(["-s", "format", "jpeg", "-s", "formatOptions", "70"])
            .args(["-Z", &THUMB_PX.to_string()])
            .arg(real)
            .arg("--out")
            .arg(&tmp);
        if finish(cmd) && fs::rename(&tmp, out).is_ok() {
            return true;
        }
        let _ = fs::remove_file(&tmp);
        false
    }

    fn enter(&self) {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.wake.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
    }

    fn leave(&self) {
        *self.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.wake.notify_one();
    }
}

/// Runs a converter to its end, for 20 seconds at most.
fn finish(mut cmd: Command) -> bool {
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return false };
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// ffmpeg on PATH or in the usual Homebrew folders (services often run with a short PATH).
pub fn ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .map(|dir| dir.join("ffmpeg"))
        .find(|p| p.is_file())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
