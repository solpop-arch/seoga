//! In-memory list behind search and "Recent". Built by walking the whole tree (0.08 s for 15,000 files) and kept briefly.
//!
//! The text of prose files (PROSE) is kept case-folded for searching. Only changed files are read again.
//! Results come from this list. Files deleted since the walk are left out; new ones appear after the next walk.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use memchr::memmem::Finder;

use crate::files::{nanos, Entry, APP};
use crate::text::{decode, ext, fold, kind, natural_cmp, nfc, quote, PROSE, TEXT_MAX};

const SEARCH_SKIP: &[&str] = &["node_modules", "__pycache__", "site-packages"]; // skipped by search only; browsing still works
const SEARCH_MAX: usize = 200;
const GREP_MAX: usize = 50;
pub const RECENT: usize = 12;
pub const RECENT_MAX: usize = 1000;
const TTL: Duration = Duration::from_secs(30);
const TTL_RECENT: Duration = Duration::from_secs(2); // "Recent" is about what just changed

/// Files that programs keep for themselves: data, settings, code, logs. They change all the time and would bury
/// the rest of "Recent". Anything else is shown, known type or not, as long as it has an extension.
fn is_machine(rel: &str) -> bool {
    const MACHINE: &[&str] = &[
        ".json",
        ".jsonl",
        ".ndjson",
        ".yaml",
        ".yml",
        ".toml",
        ".xml",
        ".plist",
        ".ini",
        ".cfg",
        ".conf",
        ".env",
        ".lock",
        ".log",
        ".pid",
        ".tmp",
        ".bak",
        ".old",
        ".part",
        ".cache",
        ".gz",
        ".zst",
        ".xz",
        ".bin",
        ".dat",
        ".db",
        ".sqlite",
        ".sqlite3",
        ".db-wal",
        ".db-shm",
        ".sqlite-wal",
        ".sqlite-shm",
        ".sqlite3-wal",
        ".sqlite3-shm",
        ".parquet",
        ".arrow",
        ".feather",
        ".npy",
        ".npz",
        ".pkl",
        ".pt",
        ".onnx",
        ".safetensors",
        ".py",
        ".pyc",
        ".js",
        ".mjs",
        ".cjs",
        ".jsx",
        ".ts",
        ".tsx",
        ".map",
        ".css",
        ".scss",
        ".rs",
        ".go",
        ".c",
        ".h",
        ".cpp",
        ".java",
        ".kt",
        ".swift",
        ".rb",
        ".php",
        ".sh",
        ".zsh",
        ".bash",
        ".sql",
        ".o",
        ".so",
        ".dylib",
        ".class",
        ".wasm",
        ".srt",
        ".vtt",
    ];
    let e = ext(rel);
    e.is_empty() || MACHINE.contains(&e.as_str())
}

struct Item {
    rel: String, // path relative to the root
    low: String, // folded path, so that searches need not fold it
    dir: bool,
    mtime: i64, // nanoseconds
    size: u64,
}

type Texts = HashMap<String, ((i64, u64), Arc<str>)>; // path -> ((modified, size), folded text)

#[derive(Default)]
struct State {
    items: Arc<Vec<Item>>,
    texts: Arc<Texts>,
    built: Option<Instant>,
}

pub struct Index {
    root: PathBuf,
    state: Mutex<State>,
}

impl Index {
    pub fn new(root: &Path) -> Index {
        Index {
            root: root.to_path_buf(),
            state: Mutex::default(),
        }
    }

    /// Walks again when stale. Other requests wait for the walk and share its result.
    pub fn warm(&self) {
        self.fresh(TTL);
    }

    /// Makes the next request walk again.
    pub fn expire(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).built = None;
    }

    fn exists(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.root.join(rel)).is_ok()
    }

    fn fresh(&self, ttl: Duration) -> (Arc<Vec<Item>>, Arc<Texts>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.built.is_none_or(|t| t.elapsed() > ttl) {
            let items = self.walk();
            st.texts = Arc::new(self.read(&items, &st.texts));
            st.items = Arc::new(items);
            st.built = Some(Instant::now());
        }
        (st.items.clone(), st.texts.clone())
    }

    fn walk(&self) -> Vec<Item> {
        let (mut items, mut stack) = (Vec::new(), vec![String::new()]);
        while let Some(rel) = stack.pop() {
            let Ok(dir) = fs::read_dir(self.root.join(&rel)) else {
                continue;
            };
            for e in dir.flatten() {
                let (Ok(name), Ok(kind), Ok(st)) =
                    (e.file_name().into_string(), e.file_type(), e.metadata())
                else {
                    continue;
                };
                // Links are not followed: every listed path is a real file inside the root
                if name.starts_with('.') || kind.is_symlink() || (rel.is_empty() && name == APP) {
                    continue;
                }
                let child = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                let is_dir = kind.is_dir();
                items.push(Item {
                    low: fold(&child),
                    rel: child.clone(),
                    dir: is_dir,
                    mtime: st.modified().map_or(0, nanos),
                    size: st.len(),
                });
                if is_dir
                    && !SEARCH_SKIP.contains(&name.as_str())
                    && !e.path().join("pyvenv.cfg").exists()
                {
                    stack.push(child);
                }
            }
        }
        items
    }

    fn read(&self, items: &[Item], old: &Texts) -> Texts {
        let mut texts = Texts::new();
        for it in items {
            if it.dir || it.size > TEXT_MAX || !PROSE.contains(&ext(&it.rel).as_str()) {
                continue;
            }
            let stamp = (it.mtime, it.size);
            match old.get(&it.rel) {
                Some(had) if had.0 == stamp => {
                    texts.insert(it.rel.clone(), had.clone());
                }
                _ => {
                    if let Ok(raw) = fs::read(self.root.join(&it.rel)) {
                        texts.insert(it.rel.clone(), (stamp, fold(&decode(&raw)).into()));
                    }
                }
            }
        }
        texts
    }

    /// Finds paths under `sub` (a folder relative to the root) that contain every term. Returns (results, truncated).
    pub fn search(&self, sub: &str, query: &str) -> (Vec<Entry>, bool) {
        let folded = fold(query);
        let terms: Vec<&str> = folded.split_whitespace().collect();
        if terms.is_empty() {
            return (Vec::new(), false);
        }
        let prefix = prefix(sub);
        let low_prefix = fold(&prefix).len();
        let words: Vec<Finder> = terms.iter().map(|t| Finder::new(t.as_bytes())).collect();
        let items = self.fresh(TTL).0;
        let mut hits = Vec::new(); // (not all terms in the name, depth, folded path, path)
        for it in items.iter() {
            let Some(tail) = it.rel.strip_prefix(&prefix) else {
                continue;
            };
            let hay = it.low.get(low_prefix..).unwrap_or(""); // nothing composes across '/', so folding keeps this offset valid
            if words.iter().all(|w| w.find(hay.as_bytes()).is_some()) {
                let base = hay.rsplit('/').next().unwrap_or("");
                let in_name = words.iter().all(|w| w.find(base.as_bytes()).is_some());
                hits.push((!in_name, tail.matches('/').count(), hay, tail, it));
            }
        }
        // Matches in the name first, then shallow ones, then natural order. Only what is shown gets sorted
        type Hit<'a> = (bool, usize, &'a str, &'a str, &'a Item);
        let order = |a: &Hit, b: &Hit| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then_with(|| natural_cmp(a.2, b.2))
                .then_with(|| a.3.cmp(b.3))
        };
        let total = hits.len();
        if total > SEARCH_MAX {
            hits.select_nth_unstable_by(SEARCH_MAX, order);
            hits.truncate(SEARCH_MAX);
        }
        hits.sort_by(order);
        let out = hits
            .iter()
            .filter(|h| self.exists(&h.4.rel))
            .map(|h| row(h.3, h.4.dir, h.4.mtime, h.4.size))
            .collect();
        (out, total > SEARCH_MAX)
    }

    /// Prose files under `sub` that contain every term, newest first. Returns (results, truncated).
    pub fn grep(&self, sub: &str, query: &str) -> (Vec<Entry>, bool) {
        let folded = fold(query);
        let terms: Vec<&str> = folded.split_whitespace().collect();
        if terms.iter().map(|t| t.chars().count()).sum::<usize>() < 2 {
            return (Vec::new(), false);
        }
        let prefix = prefix(sub);
        let words: Vec<Finder> = terms.iter().map(|t| Finder::new(t.as_bytes())).collect();
        let mut hits = Vec::new();
        let texts = self.fresh(TTL).1;
        for (rel, (stamp, text)) in texts.iter() {
            let Some(tail) = rel.strip_prefix(&prefix) else {
                continue;
            };
            if words.iter().all(|w| w.find(text.as_bytes()).is_some()) {
                let count = words[0].find_iter(text.as_bytes()).count();
                hits.push((-stamp.0, tail, count, stamp.1));
            }
        }
        hits.sort();
        let mut out = Vec::new();
        for &(mtime, tail, count, size) in hits.iter().take(GREP_MAX) {
            let rel = format!("{prefix}{tail}");
            if !self.exists(&rel) {
                continue;
            }
            let mut e = row(tail, false, -mtime, size);
            e.count = Some(count);
            // The line number of the first hit in the folded text lets us tidy only that line of the original
            let line = texts.get(&rel).and_then(|(_, text)| {
                let at = words[0].find(text.as_bytes())?;
                Some(
                    text.as_bytes()[..at]
                        .iter()
                        .filter(|b| matches!(b, b'\n' | b'\r'))
                        .count(),
                )
            });
            e.snip = Some(self.snippet(&rel, terms[0], line));
            out.push(e);
        }
        (out, hits.len() > GREP_MAX)
    }

    /// The surroundings of the first hit. `hint` is its line number (if the file changed meanwhile, search from the top).
    fn snippet(&self, rel: &str, term: &str, hint: Option<usize>) -> String {
        let mut raw = Vec::new();
        let Ok(f) = fs::File::open(self.root.join(rel)) else {
            return String::new();
        };
        if f.take(TEXT_MAX).read_to_end(&mut raw).is_err() {
            return String::new();
        }
        let text = decode(&raw);
        let cut = |line: &str| {
            let line = nfc(line);
            let low = fold(&line);
            let at = low.find(term).map(|b| low[..b].chars().count())?;
            let chars: Vec<char> = line.chars().collect();
            let (start, end) = (
                at.saturating_sub(40).min(chars.len()),
                (at + 120).min(chars.len()),
            );
            let part: String = chars[start..end].iter().collect();
            let (head, tail) = (
                if start > 0 { "… " } else { "" },
                if at + 120 < chars.len() { " …" } else { "" },
            );
            Some(format!("{head}{}{tail}", part.trim()))
        };
        let lines = || text.split(['\n', '\r']);
        hint.and_then(|n| lines().nth(n))
            .and_then(cut)
            .or_else(|| lines().find_map(cut))
            .unwrap_or_default()
    }

    /// The most recently changed files under `sub`, newest first. Without the files of programs, unless `all`.
    pub fn recent(&self, sub: &str, limit: usize, all: bool) -> Vec<Entry> {
        let prefix = prefix(sub);
        let items = self.fresh(TTL_RECENT).0;
        let mut files: Vec<&Item> = items
            .iter()
            .filter(|it| !it.dir && it.rel.starts_with(&prefix) && (all || !is_machine(&it.rel)))
            .collect();
        files.sort_unstable_by(|a, b| (b.mtime, &b.rel).cmp(&(a.mtime, &a.rel)));
        files
            .into_iter()
            .filter(|it| self.exists(&it.rel))
            .take(limit)
            .map(|it| row(&it.rel[prefix.len()..], false, it.mtime, it.size))
            .collect()
    }
}

/// Builds a result row from the list, without asking the file system again. `tail` is relative to the searched folder.
fn row(tail: &str, dir: bool, mtime: i64, size: u64) -> Entry {
    let (place, name) = tail.rsplit_once('/').unwrap_or(("", tail));
    Entry {
        name: nfc(name),
        href: quote(tail) + if dir { "/" } else { "" },
        dir,
        size: if dir { 0 } else { size },
        mtime: mtime.div_euclid(1_000_000_000),
        kind: if dir { "" } else { kind(name) },
        place: Some(nfc(place)),
        count: None,
        snip: None,
    }
}

fn prefix(sub: &str) -> String {
    if sub.is_empty() {
        String::new()
    } else {
        format!("{sub}/")
    }
}
