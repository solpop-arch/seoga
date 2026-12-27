//! Small functions for names, text and URLs.

use std::cmp::Ordering;

use unicode_normalization::{is_nfc, UnicodeNormalization};

/// Files read as text. The user's files of these types are sent as text/plain.
pub const TEXT: &[&str] = &[
    ".md", ".txt", ".log", ".json", ".jsonl", ".csv", ".tsv", ".yml", ".yaml", ".toml", ".ini",
    ".py", ".js", ".ts", ".sh", ".css", ".srt", ".vtt", ".tex", ".sql",
];
/// Prose whose content is searched. Files larger than TEXT_MAX count as data and are left out.
pub const PROSE: &[&str] = &[".md", ".txt", ".srt", ".vtt"];
pub const VIDEO: &[&str] = &[".mp4", ".m4v", ".mov", ".webm"];
const AUDIO: &[&str] = &[".mp3", ".m4a", ".wav", ".aac", ".ogg", ".flac"];
const IMAGE: &[&str] = &[".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"];
/// Types that can run scripts. The user's files of these types are sent sandboxed.
pub const ACTIVE: &[&str] = &[
    "text/html",
    "image/svg+xml",
    "application/xhtml+xml",
    "text/xml",
    "application/xml",
];
pub const TEXT_MAX: u64 = 2_000_000;

pub fn nfc(s: &str) -> String {
    if is_nfc(s) {
        return s.to_string(); // almost all text is composed already: a quick check is enough
    }
    s.nfc().collect()
}

/// Folds for searching and sorting: composed (NFC) and lower case.
pub fn fold(s: &str) -> String {
    nfc(s).to_lowercase()
}

/// Compares two folded names in natural order, so that 'part2' comes before 'part10'. Text and numbers alternate.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    /// (text before the number, number without leading zeros, rest)
    fn run(s: &str) -> (&str, Option<&str>, &str) {
        let Some(at) = s.find(|c: char| c.is_ascii_digit()) else {
            return (s, None, "");
        };
        let rest = &s[at..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        (
            &s[..at],
            Some(rest[..end].trim_start_matches('0')),
            &rest[end..],
        )
    }
    let (mut a, mut b) = (a, b);
    loop {
        let ((ta, na, ra), (tb, nb, rb)) = (run(a), run(b));
        let ord = ta.cmp(tb).then_with(|| match (na, nb) {
            (Some(x), Some(y)) => x.len().cmp(&y.len()).then_with(|| x.cmp(y)), // with equal digit counts, text order is numeric order
            _ => na.is_some().cmp(&nb.is_some()),
        });
        if ord != Ordering::Equal || na.is_none() || nb.is_none() {
            return ord;
        }
        (a, b) = (ra, rb);
    }
}

/// Sort key in natural order (takes a folded name).
#[derive(Debug, Eq)]
pub struct Natural(pub String);

impl Ord for Natural {
    fn cmp(&self, other: &Self) -> Ordering {
        natural_cmp(&self.0, &other.0)
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Natural {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

/// Lower-case extension with its dot, or an empty string.
pub fn ext(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) if i > 0 => base[i..].to_lowercase(),
        _ => String::new(),
    }
}

/// Kind of viewer that opens the file, or an empty string.
pub fn kind(name: &str) -> &'static str {
    let e = ext(name);
    let e = e.as_str();
    if e == ".pdf" {
        "pdf"
    } else if VIDEO.contains(&e) {
        "video"
    } else if AUDIO.contains(&e) {
        "audio"
    } else if IMAGE.contains(&e) {
        "image"
    } else if TEXT.contains(&e) {
        "text"
    } else {
        ""
    }
}

/// The user's code and text are sent as text/plain to be read; page parts (ours) get their real type.
pub fn content_type(name: &str, ours: bool) -> String {
    let e = ext(name);
    let e = e.as_str();
    if !ours && TEXT.contains(&e) {
        return "text/plain; charset=utf-8".into();
    }
    let guess = match e {
        ".html" | ".htm" => "text/html",
        ".css" => "text/css",
        ".js" | ".mjs" => "text/javascript",
        ".txt" | ".ftl" | ".md" => "text/plain",
        ".csv" => "text/csv",
        ".xml" => "text/xml",
        ".json" | ".map" => "application/json",
        ".xhtml" => "application/xhtml+xml",
        ".pdf" => "application/pdf",
        ".wasm" => "application/wasm",
        ".zip" => "application/zip",
        ".epub" => "application/epub+zip",
        ".svg" => "image/svg+xml",
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".avif" => "image/avif",
        ".heic" => "image/heic",
        ".ico" => "image/x-icon",
        ".bmp" => "image/bmp",
        ".mp4" | ".m4v" => "video/mp4",
        ".mov" => "video/quicktime",
        ".webm" => "video/webm",
        ".mp3" => "audio/mpeg",
        ".m4a" => "audio/mp4",
        ".wav" => "audio/wav",
        ".aac" => "audio/aac",
        ".ogg" => "audio/ogg",
        ".flac" => "audio/flac",
        ".ttf" => "font/ttf",
        ".otf" => "font/otf",
        ".woff" => "font/woff",
        ".woff2" => "font/woff2",
        _ => "application/octet-stream",
    };
    if guess.starts_with("text/") {
        format!("{guess}; charset=utf-8")
    } else {
        guess.into()
    }
}

/// UTF-8, else the legacy Korean encoding (CP949), else UTF-8 with a few broken characters.
pub fn decode(raw: &[u8]) -> String {
    let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    if let Some(s) = encoding_rs::EUC_KR.decode_without_bom_handling_and_without_replacement(raw) {
        return s.into_owned();
    }
    String::from_utf8_lossy(raw).into_owned()
}

/// Turns srt/vtt into the WebVTT that browsers read.
pub fn to_vtt(raw: &[u8]) -> String {
    let text = decode(raw).replace("\r\n", "\n");
    if text.trim_start().starts_with("WEBVTT") {
        return text;
    }
    // Comma to dot in timestamps: 00:00:01,000 -> 00:00:01.000
    let mut b = text.into_bytes();
    let stamp = |s: &[u8]| {
        s.iter().enumerate().all(|(i, c)| match i {
            2 | 5 => *c == b':',
            8 => *c == b',',
            _ => c.is_ascii_digit(),
        })
    };
    for i in 8..b.len().saturating_sub(3) {
        if b[i] == b',' && stamp(&b[i - 8..i + 4]) {
            b[i] = b'.';
        }
    }
    format!("WEBVTT\n\n{}", String::from_utf8(b).unwrap_or_default())
}

/// Percent-encodes for use in a URL. `/` is kept.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decodes. None if the result is not UTF-8.
pub fn unquote(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (
            b[i],
            b.get(i + 1).copied().and_then(hex),
            b.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push(hi * 16 + lo);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Range {
    Full,
    Part(u64, u64), // first and last byte, inclusive
    Bad,
}

/// Accepts a single 'bytes=a-b' only.
pub fn parse_range(value: Option<&str>, size: u64) -> Range {
    let Some((a, b)) = value
        .and_then(|v| v.trim().strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
    else {
        return Range::Full;
    };
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    if !digits(a) || !digits(b) || (a.is_empty() && b.is_empty()) {
        return Range::Full;
    }
    let num = |s: &str| s.parse::<u64>().unwrap_or(u64::MAX);
    if a.is_empty() {
        let n = num(b);
        return if n > 0 && size > 0 {
            Range::Part(size.saturating_sub(n), size - 1)
        } else {
            Range::Bad
        };
    }
    if size == 0 {
        return Range::Bad;
    }
    let start = num(a);
    let end = if b.is_empty() {
        size - 1
    } else {
        num(b).min(size - 1)
    };
    if start <= end && start < size {
        Range::Part(start, end)
    } else {
        Range::Bad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = vec![
            "part10.mp4",
            "part2.mp4",
            "메모.txt",
            "part2.srt",
            "007",
            "7a",
            "a1b",
            "a1",
            "a",
            "a10",
            "a2",
        ];
        names.sort_by_key(|n| Natural(fold(n)));
        assert_eq!(
            names,
            [
                "007",
                "7a",
                "a",
                "a1",
                "a1b",
                "a2",
                "a10",
                "part2.mp4",
                "part2.srt",
                "part10.mp4",
                "메모.txt"
            ]
        );
        assert_eq!(natural_cmp("007", "7"), Ordering::Equal);
        assert_eq!(
            natural_cmp("x99999999999999999999999", "x100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn decode_guesses_encoding() {
        // UTF-8 with one broken byte must not be misread as the legacy encoding
        let mut broken = "한글 자막".as_bytes().to_vec();
        broken.extend_from_slice(b"\xec\x95 ");
        broken.extend_from_slice("끝".as_bytes());
        assert_eq!(decode(&broken), "한글 자막\u{fffd} 끝");
        assert_eq!(decode(&encoding_rs::EUC_KR.encode("옛글").0), "옛글");
        assert_eq!(decode(b"\xef\xbb\xbfbom"), "bom");
    }

    #[test]
    fn vtt_from_srt() {
        assert_eq!(
            to_vtt(b"1\r\n00:00:01,000 --> 00:00:02,500\r\nhi, 1,000\r\n"),
            "WEBVTT\n\n1\n00:00:01.000 --> 00:00:02.500\nhi, 1,000\n"
        );
        assert_eq!(to_vtt(b"WEBVTT\n\nx"), "WEBVTT\n\nx");
    }

    #[test]
    fn quoting() {
        assert_eq!(
            quote("강의/슬라이드 2강.pdf"),
            "%EA%B0%95%EC%9D%98/%EC%8A%AC%EB%9D%BC%EC%9D%B4%EB%93%9C%202%EA%B0%95.pdf"
        );
        assert_eq!(unquote("%EA%B0%95%20a%2").as_deref(), Some("강 a%2"));
        assert_eq!(unquote("%ff"), None);
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range(None, 10), Range::Full);
        assert_eq!(parse_range(Some("bytes=2-5"), 10), Range::Part(2, 5));
        assert_eq!(parse_range(Some("bytes=-3"), 10), Range::Part(7, 9));
        assert_eq!(parse_range(Some("bytes=8-"), 10), Range::Part(8, 9));
        assert_eq!(parse_range(Some("bytes=8-99"), 10), Range::Part(8, 9));
        assert_eq!(parse_range(Some("bytes=50-"), 10), Range::Bad);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Range::Bad);
        assert_eq!(parse_range(Some("bytes=a-b"), 10), Range::Full);
    }

    #[test]
    fn kinds_and_types() {
        assert_eq!(
            (
                kind("a.PDF"),
                kind("x.mov"),
                kind("n.md"),
                kind(".bashrc"),
                kind("p.html")
            ),
            ("pdf", "video", "text", "", "")
        );
        assert_eq!(content_type("a.css", false), "text/plain; charset=utf-8");
        assert_eq!(content_type("a.css", true), "text/css; charset=utf-8");
        assert_eq!(
            content_type("a.mjs", true),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("a.bcmap", true), "application/octet-stream");
    }
}
