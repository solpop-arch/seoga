// Saving files, shared by the listing and the viewer. A file is {name, href, size}; name may be a path.
// iPads claim to be Macs, so check for touch points
const ios = /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
const canPick = !ios && !!window.showDirectoryPicker;
const sum = files => files.reduce((n, f) => n + f.size, 0);

// iPhone and iPad: hand files to the share sheet, which has Print, Save to Files and Photos.
// Sharing needs the files in memory, so large ones are downloaded the plain way
const SHARE_MAX = 200e6;
const canShare = files => ios && !!navigator.canShare && sum(files) <= SHARE_MAX;
const plain = f => { location.href = f.href + "?dl"; };
const PLACE = "See Files › Downloads";  // where Safari puts plain downloads

let held = null;
// The files with their content. Folders are left out of the names: the share sheet has none
async function grab(files, say) {
  const total = Math.max(sum(files), 1), used = new Set(), list = [];
  let got = 0;
  for (const f of files) {
    const r = await fetch(f.href), parts = [];
    if (!r.ok) throw 0;
    for (const reader = r.body.getReader(); ;) {
      const { done, value } = await reader.read();
      if (done) break;
      parts.push(value); got += value.byteLength;
      say(Math.min(100, Math.floor(got / total * 100)) + "%");
    }
    const base = f.name.split("/").pop(), dot = base.lastIndexOf(".");
    const [stem, end] = dot > 0 ? [base.slice(0, dot), base.slice(dot)] : [base, ""];
    let name = base;
    for (let n = 1; used.has(name.toLowerCase()); n++) name = stem + " (" + n + ")" + end;
    used.add(name.toLowerCase());
    list.push(new File(parts, name, { type: (r.headers.get("Content-Type") || "").split(";")[0] }));
  }
  return list;
}
// Returns "done", "closed" (by the user), "again" (needs one more tap) or "no" (sharing is not possible)
async function share(b, files) {
  const label = b.dataset.label = b.dataset.label || b.textContent, key = files.map(f => f.href).join("\n");
  if (!canShare(files)) return "no";
  if (b.dataset.busy) return "closed";
  b.dataset.busy = "1";
  try {
    if (!held || held.key !== key) { held = null; held = { key, list: await grab(files, t => { b.textContent = t; }) }; }
    b.textContent = label;
    if (!navigator.canShare({ files: held.list })) return "no";
    await navigator.share({ files: held.list });
    return "done";
  } catch (e) {
    b.textContent = label;
    if (e && e.name === "AbortError") return "closed";
    // The tap expired during the download: one more tap opens the sheet at once
    if (held && e && e.name === "NotAllowedError") { b.textContent = "Tap to save"; return "again"; }
    return "no";
  } finally { delete b.dataset.busy; }
}

// Desktop Chrome and Edge: save into a folder that is chosen once and remembered
const folderStore = async (mode, run) => {  // folder handles can only be kept in IndexedDB
  const db = await new Promise((ok, no) => {
    const q = indexedDB.open("seoga", 1);
    q.onupgradeneeded = () => q.result.createObjectStore("kv");
    q.onsuccess = () => ok(q.result); q.onerror = () => no(q.error);
  });
  try {
    return await new Promise((ok, no) => {
      const q = run(db.transaction("kv", mode).objectStore("kv"));
      q.onsuccess = () => ok(q.result); q.onerror = () => no(q.error);
    });
  } finally { db.close(); }
};
const showFolder = dir => { document.querySelector("#where").title = dir ? "Saving to “" + dir.name + "”. Choose another folder" : "Choose folder"; };
async function target(again) {
  let dir = again ? null : await folderStore("readonly", kv => kv.get("folder")).catch(() => null);
  if (dir && await dir.requestPermission({ mode: "readwrite" }) !== "granted") dir = null;
  if (dir) return dir;
  dir = await showDirectoryPicker({ id: "seoga", mode: "readwrite" });
  try { await folderStore("readwrite", kv => kv.put(dir, "folder")); } catch (e) {}
  showFolder(dir);
  return dir;
}
// A name that is still free: never overwrite or mix with what is in the user's folder
async function free(dir, name) {
  const dot = name.lastIndexOf("."), [stem, end] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let n = 0; ; n++) {
    const next = n ? stem + " (" + n + ")" + end : name;
    try { await dir.getFileHandle(next); }
    catch (e) { if (e.name === "NotFoundError") return next; if (e.name !== "TypeMismatchError") throw e; }
  }
}
// list() gives the files; it runs after the folder is chosen, because choosing needs a fresh click.
// Returns whether everything was saved
async function save(b, list, again) {
  const label = b.dataset.label = b.dataset.label || b.textContent;
  if (b.dataset.busy) return false;
  b.dataset.busy = "1";
  const stay = ev => ev.preventDefault();  // leaving the page would stop the download
  let root = null, ok = false;
  try {
    root = await target(again);
    addEventListener("beforeunload", stay);
    const files = await list(), total = Math.max(sum(files), 1), tops = new Map();
    let got = 0, n = 0;
    b.textContent = "0%";
    for (const f of files) {
      const path = f.name.split("/"), name = path.pop();
      let dir = root;
      for (const [i, part] of path.entries()) {
        if (!i && !tops.has(part)) tops.set(part, await free(root, part));
        dir = await dir.getDirectoryHandle(i ? part : tops.get(part), { create: true });
      }
      const r = await fetch(f.href), as = await free(dir, name);
      if (!r.ok) throw 0;
      n++;
      const count = new TransformStream({ transform(part, out) {
        got += part.byteLength;
        b.textContent = (files.length > 1 ? n + "/" + files.length + " · " : "") + Math.min(100, Math.floor(got / total * 100)) + "%";
        out.enqueue(part);
      } });
      const file = await dir.getFileHandle(as, { create: true });
      try { await r.body.pipeThrough(count).pipeTo(await file.createWritable()); }
      catch (e) { await dir.removeEntry(as).catch(() => {}); throw e; }
    }
    b.textContent = "Saved to " + root.name;
    ok = true;
  } catch (e) {
    if (e && e.name === "AbortError") b.textContent = label;  // closed by the user
    else {
      b.textContent = "Failed";
      // the folder may be gone: ask again next time
      if (e && e.name === "NotFoundError") { folderStore("readwrite", kv => kv.delete("folder")).catch(() => {}); showFolder(null); }
    }
  }
  removeEventListener("beforeunload", stay);
  delete b.dataset.busy;
  setTimeout(() => { if (!b.dataset.busy) b.textContent = label; }, 3000);
  return ok;
}
