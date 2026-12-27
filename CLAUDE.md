# seoga

A web view of one folder for phones and other devices. It can take uploads if allowed, and never changes or deletes files. Login is left to a reverse proxy in front. A single Rust binary. Usage is in [README.md](README.md).

Everything in this repository is in English: code, comments, UI, docs and commit messages. Korean appears only in test data that checks encodings and Hangul normalization, and in the meaning of the name.

## Project

- Code: `src/` (`lib.rs` server and routes, `files.rs` listings, subtitles, thumbnails and video frames, `index.rs` search and Recent, `text.rs` name, text and URL functions, `assets.rs` embedded page parts, `upload.rs` receiving files, `zip.rs` ZIP written while it is sent, `main.rs` options), `build.rs` (embeds `ui/` and `vendor/`), `ui/` (templates: `list.html`, `view.html`, shared `base.css` and `save.js`), `vendor/` (unmodified releases of PDF.js, marked and DOMPurify; versions in each `VERSION`). Tests: `tests/web.rs` (starts the server and checks each URL) and unit tests in `text.rs`.
- Checks: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`. Keep dependencies few (tiny_http, serde_json, encoding_rs, unicode-normalization, httpdate, memchr, crc32fast).
- Build and run: `cargo build --release`, then `target/release/seoga` (options in the README). After a change, rebuild and restart the running process.
- For work on `ui/` only, start with `--assets .` and reload the page. Rebuild when done so that the binary has the change.
- Version: `version` in `Cargo.toml` is the only place. It shows at the bottom of every listing and in `--version`. Raise it when a change is released.
- Keep addresses, paths and deployment settings of particular machines out of this repository. What differs by machine is an option.
- The server only inserts JSON (`__DATA__`) into the templates. Drawing, sorting and search pages are done by their scripts.

## URLs

- `/<folder>/` listing, `/<file>` the file itself (Range, 304), `/<file>?view` viewer (PDF, video, audio, image, text), `/<file>?dl` download, `/<image>?thumb` thumbnail, `/<video>?frame=SECONDS` a JPEG of that moment, `/<subtitle>?vtt` subtitles as WebVTT, `/_app/…` parts from `vendor/`.
- Selection: `POST /<folder>/?pick` with a JSON array of hrefs returns `{zip, files: [{name, href, size}]}`, folders expanded. `/<folder>/?zip=N` downloads it as a ZIP. The last 16 selections are kept in memory.
- Upload: `POST /<folder>/?upload=ID&name=NAME&size=TOTAL&at=START` with one piece as `application/octet-stream` returns `{name}`, null until the file is complete. `?upload=ID&cancel` removes an unfinished one. There are no other POSTs. Both kinds need a content type that other sites cannot send without permission.
- JSON for a folder (with `?json=1`): nothing else for the listing, `q=terms` search names, `q=terms&text=1` search content, `recent=N` recently changed files (`all=1` with the data files of programs). Searches look below that folder only.
- All links are relative, so a proxy can mount the server under a path. The viewer finds its parts through `D.app` (`../` per level + `_app/`).

## Behaviour

- Search: paths below the current folder that contain every term (all terms in the name first, 200 at most). Then prose (`PROSE`: md, txt, srt, vtt up to 2 MB) that contains every term, newest first, 50 at most, with the line of the first term. Opening a hit marks the terms and scrolls to the first (`#q=`).
- List (`Index`): names, times and prose content stay in memory for 30 seconds, for Recent 2 seconds, and are read again after an upload (only changed prose is read again; about 50 MB for 15,000 files). Paths are also stored folded. Files deleted since are left out of all results. Virtual environments (`pyvenv.cfg`), `node_modules`, `site-packages` and `__pycache__` are not walked, but can be browsed.
- Start page: "Continue" (unfinished video and audio, remembered by each browser; files that are gone are left out) and "Recent" above the folders. Recent is simply the newest files below the root, 12 at first and more on request. The data, settings, code and logs of programs (`is_machine`) are left out; the line under the list says so and can include them (remembered). Do not add rules that the page does not state.
- An open listing asks again when it comes back to the front, and redraws if something changed.
- Upload (`--upload`, off by default): button or drop, into the folder shown. The browser sends pieces of 8 MB, because proxies such as web-hub hold a request in memory, and repeats a piece when the connection is lost. Pieces are collected in a hidden `.seoga-ID.part` in the target folder, which gets its name when complete. Nothing is overwritten (`name (1).ext`). Parts older than a day are removed at the next upload to that folder. Folders cannot be uploaded.
- Text: Markdown is rendered by marked and sanitized by DOMPurify. Other prose gets a reading width, code and data a monospaced font. Above 1.5 MB only the beginning is shown. The text size is remembered.
- Images: folders where images are more than half of the files open as a grid (switching to the list is remembered). Thumbnails come from macOS `sips` and are kept in `thumbs/` in the `--cache` folder (default `~/Library/Caches/seoga` on macOS, `~/.cache/seoga` elsewhere). The original is sent if it is under 80 KB, or if `sips` is missing or fails.
- PDF: always shown by PDF.js, whatever the browser settings, fetching only the pages needed. The Print button is in the viewer only, not in listings. It waits for the document and calls PDF.js printing. On iPhone and iPad it downloads the file and hands it to the share sheet (then Print), or opens the file itself if sharing is unavailable or the file is over 200 MB.
- Download: the button in the viewer, the arrow on each row (files and folders) and image tile of a listing, and Select with Save for several entries, also in search results. A selection survives sorting and searching. "Continue" rows cannot be selected. Rows and selections share the bar at the bottom, which shows progress and result. Hidden files and links inside folders are left out. How it saves depends on the browser (`ui/save.js`; needs HTTPS or localhost):
  - Desktop Chrome and Edge (`showDirectoryPicker`): the first download asks for a folder, later ones go there without asking (handle in IndexedDB); ▾ chooses another. Folders are recreated there. Nothing is overwritten (`name (1).ext`).
  - iPhone and iPad: the share sheet (Save to Files, Photos). Pages cannot choose or remember a folder there. Folders are shared as loose files. Sharing needs the content in memory, so up to 200 MB go at once; more goes in steps with one tap each, a single larger file is downloaded to Safari's folder, and more than six steps become a ZIP. WebKit accepts `share()` only shortly after a tap, so after a slow fetch the button says "Tap to save".
  - Elsewhere: up to 10 files are downloaded one by one; more, or folders, as a ZIP.
  - Above 2 GB the page asks before expanding folders.
- Video and audio: the position, speed (1, 1.25, 1.5, 2) and subtitle switch are remembered by the browser. Subtitles come from an srt/vtt of the same name, or the only one in a folder with a single video. Audio moves on to the next audio file.
- Preview while skipping or scrubbing: on `seeking`, the viewer shows the time and a frame made by `ffmpeg` (0.1 s even for files over 1 GB; not stored), and hides it 1.2 seconds after the video has caught up. One request at a time, the latest position wins. Without `ffmpeg` there is no preview.
- Refused: entries starting with `.`, links that lead outside the root, and any Host other than `localhost`, `127.0.0.1` and `--allow-host`. HTML and SVG from the folder are sent with `Content-Security-Policy: sandbox allow-scripts` so that they cannot reach other pages on the origin.

## Design

- Follows the principles of the Vercel entry in awesome-design-md: three neutral backgrounds (`--bg`, `--card`, `--inset`), 1px lines, one accent colour (`--link`), 14px text, 12px monospace for sizes and dates, 6 to 8px corners. Use colours only through the variables in `base.css`.
- Ideas taken from dufs (search in subfolders, notice when cut off, column sorting) and FileBrowser Quantum (search as you type, previous/next in the viewer). Saving on iPhone follows cobalt (second tap when the first has expired, size limit for sharing) and PairDrop (share sheet at once).

## Gotchas

- The user's `.css`, `.js` and similar files are sent as `text/plain` to be read. Page parts get their real type (`.mjs` is `text/javascript`) only under `/_app/`. Served any other way, `nosniff` makes the browser block them.
- macOS file names may be decomposed (NFD). Display and search use NFC; `href` keeps the name as it is on disk.
- `[hidden]` is `display:none!important` in `base.css`, so that classes that set `display`, such as `.btn`, do not override it.
- Text is tried as UTF-8, then CP949, then lenient UTF-8. Falling back to CP949 without the last step garbles a whole file over one broken byte. `text::decode` and `view.html` use the same order.
- tiny_http sends replies over 32 KB chunked by default, without Content-Length. All replies use `with_chunked_threshold(usize::MAX)`: video seeking and proxies need the length.
- ZIP entries are stored uncompressed with sizes and checksums in the local header, because some unpackers fail on stored files with a trailing data descriptor. Each file is therefore read twice. `Zip::new` computes the exact length from the same functions that write the headers; a file that changes meanwhile breaks the download instead of corrupting it.
- `nfc()` only does a quick check on text that is composed already. Composing character by character makes content search several times slower.
- Thumbnails stay when the original changes or goes away. The folder can be deleted at any time.
- Services often run with a short `PATH`, so `ffmpeg` is also looked up in the Homebrew folders.
- Intermediate build files are in `~/.cargo/build/seoga`, shared by all working trees (`.cargo/config.toml`). Delete that folder to clear them. Cargo reads the setting from the folder it runs in, so run it inside the repository, not with `--manifest-path` from elsewhere.
- A folder named `_app` directly under the root collides with the page parts and is not listed.
