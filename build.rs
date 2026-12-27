//! Embeds the files of ui/ and vendor/ into the binary (OUT_DIR/assets.rs).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{env, fs};

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let mut names: Vec<_> = fs::read_dir(dir)
        .expect("cannot read the assets folder")
        .flatten()
        .collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let path = e.path();
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            walk(&path, base, out);
        } else {
            let key = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((key, path));
        }
    }
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut files = Vec::new();
    for top in ["ui", "vendor"] {
        println!("cargo:rerun-if-changed={top}");
        walk(&root.join(top), &root, &mut files);
    }
    files.sort(); // looked up by binary search at run time
    let mut newest = 0u64;
    let mut src = String::from("pub static EMBEDDED: &[(&str, &[u8])] = &[\n");
    for (key, path) in &files {
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        let secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        newest = newest.max(secs);
        writeln!(
            src,
            "    ({key:?}, include_bytes!({:?})),",
            path.to_string_lossy()
        )
        .unwrap();
    }
    writeln!(src, "];\npub const EMBEDDED_MTIME: u64 = {newest};").unwrap();
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("assets.rs"),
        src,
    )
    .unwrap();
}
