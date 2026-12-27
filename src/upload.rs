//! Receiving files. The browser sends a file in pieces, so that a proxy which holds requests in memory copes
//! with large files and a lost connection costs one piece only.
//!
//! Pieces are collected in a hidden file in the target folder, which gets its real name when complete.
//! Existing files are never overwritten.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::text::nfc;

const PIECE_MAX: u64 = 32_000_000;
const NAME_MAX: usize = 255; // bytes, the limit of common file systems
const ABANDONED: Duration = Duration::from_secs(24 * 3600);
const DONE_MAX: usize = 64;

pub struct Piece<'a> {
    pub id: &'a str, // chosen by the browser, the same for all pieces of a file
    pub name: &'a str,
    pub at: u64,   // where this piece starts
    pub size: u64, // of the whole file
    pub len: u64,  // of this piece
}

#[derive(Default)]
pub struct Uploads {
    done: Mutex<VecDeque<(String, String)>>, // id, final name: answers a repeated last piece whose reply was lost
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, msg)
}

fn part(dir: &Path, id: &str) -> io::Result<PathBuf> {
    let ok = (8..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| dir.join(format!(".seoga-{id}.part")))
        .ok_or_else(|| bad("bad upload id"))
}

/// A plain, visible file name, or None.
fn clean(name: &str) -> Option<String> {
    let name = nfc(name.trim());
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= NAME_MAX
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control);
    ok.then_some(name)
}

impl Uploads {
    /// Adds one piece. Returns the final name once the file is complete.
    pub fn add(&self, dir: &Path, p: &Piece, body: &mut dyn Read) -> io::Result<Option<String>> {
        let temp = part(dir, p.id)?;
        let name = clean(p.name).ok_or_else(|| bad("this name is not allowed"))?;
        if p.len > PIECE_MAX || p.at.checked_add(p.len).is_none_or(|end| end > p.size) {
            return Err(bad("bad piece"));
        }
        let known = |id: &str| {
            let done = self.done.lock().unwrap_or_else(|e| e.into_inner());
            done.iter().find(|d| d.0 == id).map(|d| d.1.clone())
        };
        if let Some(name) = known(p.id) {
            return Ok(Some(name));
        }
        if p.at == 0 {
            sweep(dir);
        }
        let mut f = OpenOptions::new()
            .write(true)
            .create(p.at == 0)
            .truncate(false)
            .open(&temp)?;
        if f.metadata()?.len() < p.at {
            return Err(bad("an earlier piece is missing"));
        }
        f.set_len(p.at)?; // a repeated piece replaces the first attempt
        f.seek(SeekFrom::Start(p.at))?;
        if io::copy(&mut body.take(p.len), &mut f)? != p.len {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "cut off"));
        }
        if p.at + p.len < p.size {
            return Ok(None);
        }
        f.sync_all()?;
        drop(f);
        let name = settle(&temp, dir, &name)?;
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        done.push_back((p.id.to_string(), name.clone()));
        if done.len() > DONE_MAX {
            done.pop_front();
        }
        Ok(Some(name))
    }

    /// Forgets an unfinished file.
    pub fn cancel(&self, dir: &Path, id: &str) -> io::Result<()> {
        match fs::remove_file(part(dir, id)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Gives the finished file its name, or the next free one: `name (1).ext`.
fn settle(temp: &Path, dir: &Path, name: &str) -> io::Result<String> {
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    for n in 0.. {
        let next = if n == 0 {
            name.to_string()
        } else {
            format!("{stem} ({n}){end}")
        };
        let to = dir.join(&next);
        // Linking fails if the name is taken, also when another program takes it at this moment
        match fs::hard_link(temp, &to) {
            Ok(()) => {
                fs::remove_file(temp)?;
                return Ok(next);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            // A file system without hard links
            Err(_) if fs::symlink_metadata(&to).is_ok() => continue,
            Err(_) => return fs::rename(temp, &to).map(|()| next),
        }
    }
    unreachable!()
}

/// Removes pieces that nobody continued.
fn sweep(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let ours = name
            .to_str()
            .is_some_and(|n| n.starts_with(".seoga-") && n.ends_with(".part"));
        let old = || {
            let age = e.metadata().and_then(|m| m.modified()).ok()?.elapsed();
            Some(age.ok()? > ABANDONED)
        };
        if ours && old() == Some(true) {
            let _ = fs::remove_file(e.path());
        }
    }
}
