# seoga

**Your files on your phone, over Tailscale.** Point seoga at a folder on your Mac or home server, and browse, search, read, watch and print what is inside from any device on your tailnet. No cloud, no app to install.

![Four phone screens: start page, search, PDF viewer, and video with a preview of the new position](docs/screenshots.png)

*Seoga* (서가) is Korean for "bookshelf".

- **One binary.** Written in Rust, with the pages and PDF.js built in. No database, no configuration file, nothing loaded from a CDN.
- **Large files open at once.** PDFs and videos are fetched in parts, only as far as you look.
- **Search in names and content**, subfolders included. Press `/` to search, `Esc` to clear.
- **Viewers** for PDF (with printing, also on phones), video, audio, images, Markdown and text, with previous/next inside the folder.
- **Video**: resumes where you stopped, remembers the speed, picks up `.srt`/`.vtt` files next to the video, and previews the picture while you skip or scrub.
- **Start page** with unfinished videos and recently changed documents. Folders of images open as a grid.
- **Save one file, several, or whole folders**, straight from the listing or from search results. Desktop Chrome and Edge save into a folder you choose once. iPhone and iPad open the share sheet, with Save to Files and Photos. Other browsers get files or a ZIP.
- **Upload from your phone**, if you allow it with `--upload`: photos and files of any size, into the folder you are looking at. On a computer, drop them on the page. An interrupted connection is picked up again.
- **Your files stay as they are.** Nothing can be edited, overwritten or deleted, and without `--upload` nothing can be added. Hidden files and links that lead outside the folder are not served.

## Quick start

```bash
cargo build --release
```

```bash
./target/release/seoga --root ~/Documents
```

Then open http://localhost:7792/.

## With Tailscale

Start seoga with the name of your machine on the tailnet:

```bash
./target/release/seoga --root ~/Documents --allow-host my-mac.my-tailnet.ts.net
```

Then let [Tailscale Serve](https://tailscale.com/kb/1312/serve) put HTTPS in front of it:

```bash
tailscale serve --bg 7792
```

Open `https://my-mac.my-tailnet.ts.net/` on your phone. Only devices that can reach this machine on your tailnet can see it. seoga itself has no login, so do not use Tailscale Funnel, which would open the folder to the whole internet.

## Options

| Option | Default | Meaning |
|---|---|---|
| `--root DIR` | required | Folder to show |
| `--port N` | `7792` | Port |
| `--title NAME` | `Files` | Name of the top folder |
| `--allow-host HOST` | none | Accept this `Host` too (repeatable) |
| `--upload` | off | Let visitors add files |
| `--cache DIR` | `seoga` in the user cache folder | Where thumbnails are kept |
| `--assets DIR` | none | Read `ui/` and `vendor/` from this folder instead of the binary |

## Behind another proxy

seoga has **no login** and listens on 127.0.0.1 only. Without Tailscale, put a reverse proxy in front that handles login and encryption.

- All links are relative, so it can live under a path such as `/files/`. The proxy must strip that prefix.
- Requests whose `Host` is not `localhost:PORT` or `127.0.0.1:PORT` are refused. If your proxy passes the outside name through, add it: `--allow-host files.example.com`.
- HTML and SVG files from the folder are sent with `Content-Security-Policy: sandbox`, so they cannot touch other pages or cookies on the same origin.

## Good to know

- Video previews need [`ffmpeg`](https://ffmpeg.org) on the `PATH` or in a Homebrew folder. Without it, videos play as usual with no preview.
- Thumbnails are made with `sips`, which ships with macOS. Elsewhere the grid shows the original images.
- The search list (names, and the content of md, txt, srt and vtt files) is kept in memory. Virtual environments and `node_modules` are not searched.
- With `--upload`, everyone who can open the page can add files. A name that is taken becomes `name (1).ext`.
- Text is read as UTF-8, or as CP949 for old Korean files.
- Developed and used on macOS. It should build on Linux, but that is untested.

## Tests

```bash
cargo test
```

## License

[MIT](LICENSE).

`vendor/` holds unmodified releases of [PDF.js](https://github.com/mozilla/pdf.js) (Apache-2.0), [marked](https://github.com/markedjs/marked) (MIT) and [DOMPurify](https://github.com/cure53/DOMPurify) (MPL-2.0 OR Apache-2.0), which are built into the binary. See `VERSION` and `LICENSE` in each folder.
