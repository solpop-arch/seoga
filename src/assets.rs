//! Page templates (ui/) and third-party parts (vendor/). Served from the binary, or from a folder given with `--assets`.

use std::borrow::Cow;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub struct Assets {
    dir: Option<PathBuf>,
}

impl Assets {
    pub fn new(dir: Option<PathBuf>) -> Assets {
        Assets {
            dir: dir.and_then(|d| fs::canonicalize(d).ok()),
        }
    }

    /// Looks up names such as `ui/list.html` or `vendor/pdfjs/web/viewer.html`. Returns (content, modified time).
    pub fn get(&self, key: &str) -> Option<(Cow<'static, [u8]>, SystemTime)> {
        match &self.dir {
            None => {
                let at = EMBEDDED.binary_search_by(|(k, _)| (*k).cmp(key)).ok()?;
                Some((
                    Cow::Borrowed(EMBEDDED[at].1),
                    UNIX_EPOCH + Duration::from_secs(EMBEDDED_MTIME),
                ))
            }
            Some(dir) => {
                let path = fs::canonicalize(dir.join(key)).ok()?;
                if !path.starts_with(dir) || !path.is_file() {
                    return None;
                }
                let modified = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .unwrap_or(UNIX_EPOCH);
                Some((Cow::Owned(fs::read(&path).ok()?), modified))
            }
        }
    }

    pub fn text(&self, key: &str) -> String {
        self.get(key)
            .map(|(b, _)| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }
}
