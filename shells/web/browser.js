import init, {start, BrowserProject, add_cube, extension_file, open_file, open_error} from "./molviz_web.js";
import {archiveUrl, listRemote, readRemote} from "./webdav.js";

let database;
function db() {
  return database ??= new Promise((resolve, reject) => {
    const request = indexedDB.open("molviz-projects", 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore("projects");
      request.result.createObjectStore("files");
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function record(store, key, value) {
  const connection = await db();
  return new Promise((resolve, reject) => {
    const write = value !== undefined;
    const tx = connection.transaction(store, write ? "readwrite" : "readonly");
    const table = tx.objectStore(store);
    const request = write ? table.put(value, key) : table.get(key);
    tx.oncomplete = () => resolve(request.result);
    tx.onabort = tx.onerror = () => reject(tx.error || request.error);
  });
}

let selection = 0;
const session = new Map();
async function run(operation) {
  const id = ++selection;
  try {
    await operation(id);
  } catch (error) {
    if (selection === id) open_error(error.message || String(error));
  }
}

async function snapshot(key, project) {
  session.delete(key);
  session.set(key, project);
  if (session.size > 24) session.delete(session.keys().next().value);
  // If storage is full the current session can still open this project.
  await record("projects", key, project).catch(() => {
    open_error("The browser could not cache this selection for the next session.");
  });
}

async function reopen(key, id) {
  const project = session.get(key) ?? await record("projects", key);
  if (!project) throw new Error("The browser has cleared this selection. Open the source again.");
  if (project.remote) {
    await openRemote(key, project.name + " (cached)", project.entries, null, id);
  } else {
    await openLocal(key, project, id);
  }
}

async function openLocal(key, project, id) {
  const {entries, name, single} = project;
  if (single) {
    const bytes = new Uint8Array(await entries[0].file.arrayBuffer());
    if (id === selection) open_file(name, key, bytes);
    return;
  }
  const files = new Map(entries.map(({path, file}) => [path, file]));
  await openProject(key, name, entries, async ({file, path}, length) => {
    const blob = path === ".molviz/project.toml" ? file.slice(0, 1 << 20) : file.slice(0, length);
    return blob.arrayBuffer();
  }, path => files.get(path).arrayBuffer(), id);
}

async function openProject(key, name, entries, head, load, id) {
  const source = new BrowserProject();
  let transferred = false;
  try {
    const length = source.head_size();
    for (const entry of entries) {
      if (id !== selection) return;
      const bytes = await head(entry, length);
      entry.included = source.add(entry.path, entry.size ?? entry.file?.size ?? Number.MAX_SAFE_INTEGER, new Uint8Array(bytes));
      entry.prefetch = entry.included && source.should_prefetch(entry.path);
    }
    if (id === selection) {
      transferred = true;
      source.open(key, name, load);
    }
  } finally {
    if (!transferred) source.free();
  }
}

async function local(entries, folder, id) {
  if (!entries.length && !folder) throw new Error("The selection contains no files.");
  const single = !folder && entries.length === 1;
  entries.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
  const name = folder || (single ? entries[0].file.name : entries[0].file.name + " + " + (entries.length - 1));
  // The picker withholds absolute paths. Include the file manifest to distinguish same-named sources.
  const manifest = entries.map(({path, file}) => [path, file.size, file.lastModified]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify(manifest)));
  const fingerprint = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  const key = "browser://" + fingerprint + "/" + name;
  const project = {entries, single, name};
  await openLocal(key, project, id);
  if (id === selection) {
    const retained = single ? entries : entries.filter(entry => entry.included);
    await snapshot(key, {...project, entries: retained});
  }
}

function accessFailed(error) {
  return error instanceof TypeError || error?.name === "TimeoutError";
}

function showDavHelp(link) {
  // A denied preflight and a network error are intentionally indistinguishable
  // to fetch. Offer a user-initiated download, never a third-party proxy.
  const help = document.querySelector("#dav-help");
  const download = help.querySelector("a");
  const archive = archiveUrl(link);
  download.hidden = !archive;
  if (archive) download.href = archive;
  else download.removeAttribute("href");
  help.querySelector("code").textContent = location.origin;
  if (!help.open) help.showModal();
}

async function openRemote(key, name, entries, access, id) {
  const byPath = new Map(entries.map(e => [e.path, e]));
  const downloads = new Map();
  const fetchBody = async entry => {
    const cacheKey = [key, entry.path, entry.cacheVersion];
    const cached = await record("files", cacheKey).catch(() => null);
    if (cached) return cached;
    if (!access) throw new Error(entry.path + " has not been cached. Reconnect with File > Open link.");
    const bytes = await readRemote(access, entry);
    await record("files", cacheKey, bytes).catch(() => {});
    return bytes;
  };
  function body(entry) {
    if (!downloads.has(entry.path)) {
      downloads.set(entry.path, fetchBody(entry).finally(() => downloads.delete(entry.path)));
    }
    return downloads.get(entry.path);
  }
  await openProject(key, name, entries, async (entry, length) => {
    if (entry.head) return entry.head;
    const bytes = await readRemote(access, entry, entry.path === ".molviz/project.toml" ? 1 << 20 : length);
    entry.head = bytes;
    return bytes;
  }, async path => {
    try {
      return await body(byPath.get(path));
    } catch (error) {
      // Lazy file loads can fail even after a successful PROPFIND and range read.
      if (access && selection === id && accessFailed(error)) showDavHelp(access.link);
      throw error;
    }
  }, id);
  return body;
}

async function connect(link, url, user, password, id) {
  const parsed = new URL(url);
  if (!["http:", "https:"].includes(parsed.protocol) || parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error("Enter an HTTP(S) folder URL without embedded credentials or query parameters.");
  }
  const name = new URL(link).hostname + " · " + (new URL(link).pathname.split("/").filter(Boolean).pop() || "/");
  const key = "browser://dav/" + encodeURIComponent(user) + "/" + encodeURIComponent(parsed.href) + "/" + name;
  const access = {url: parsed, user, password, link};
  const previous = session.get(key) ?? await record("projects", key).catch(() => null);
  try {
    await loadRemote(key, name, access, previous, id);
  } catch (error) {
    if (selection !== id) return;
    if (!accessFailed(error)) throw error;
    if (previous) return reopen(key, id);
    showDavHelp(link);
    open_error("WebDAV unavailable. Check the connection or open a downloaded file.");
  }
}

async function loadRemote(key, name, access, previous, id) {
  const entries = await listRemote(access);
  if (selection !== id) return;
  const oldEntries = new Map(previous?.entries.map(e => [e.path, e]));
  const revision = crypto.randomUUID();
  for (const entry of entries) {
    const old = oldEntries.get(entry.path);
    entry.cacheVersion = entry.version || revision;
    if (entry.version && entry.version === old?.version && entry.size === old.size) entry.head = old.head;
  }
  const body = await openRemote(key, name, entries, access, id);
  if (id !== selection) return;
  await snapshot(key, {remote: true, entries: entries.filter(entry => entry.included), name});
  // As on desktop, warm small data files for offline use without delaying the viewer.
  let budget = 256 << 20;
  for (const entry of entries) {
    if (selection !== id) break;
    if (entry.prefetch && entry.size > entry.head.byteLength && entry.size <= (32 << 20) && entry.size <= budget) {
      budget -= entry.size;
      await body(entry).catch(() => {});
    }
  }
}

async function walk(entry, prefix, entries) {
  const path = prefix + entry.name;
  if (entry.isFile) {
    const file = await new Promise((ok, fail) => entry.file(ok, fail));
    entries.push({path, file});
  } else if (entry.isDirectory) {
    const reader = entry.createReader();
    while (true) {
      const batch = await new Promise((ok, fail) => reader.readEntries(ok, fail));
      if (!batch.length) break;
      for (const child of batch) await walk(child, path + "/", entries);
    }
  }
}

export function openRecent(key) {
  return run(id => reopen(key, id));
}

export function openLink(link, url, user, password) {
  return run(id => connect(link, url, user, password, id));
}

async function main() {
  if (!navigator.gpu || !await navigator.gpu.requestAdapter()) throw new Error("Molviz requires WebGPU. Enable hardware acceleration or use a browser with WebGPU support.");
  const canvas = document.querySelector("#viewer");
  const picker = document.querySelector("#picker");
  const folder = document.querySelector("#folder");
  const davHelp = document.querySelector("#dav-help");
  davHelp.querySelector("#dav-pick").onclick = () => {
    davHelp.close();
    picker.click();
  };
  davHelp.querySelector("#dav-close").onclick = () => davHelp.close();
  await init();
  const cubes=document.querySelector("#cubes");
  let cubeGeneration=0;
  cubes.onchange=async()=>{
    const files=Array.from(cubes.files), generation=cubeGeneration;
    cubes.value="";
    try{ for(const f of files) add_cube(generation,f.name,new Uint8Array(await f.arrayBuffer())); }
    catch(error){open_error(String(error));}
  };
  const extension = document.querySelector("#extension");
  const pickExtension = (id, suffix) => {
    extension.value = "";
    extension.accept = "." + suffix;
    extension.onchange = async () => {
      const file = extension.files[0];
      if (!file) return;
      const limit = id ? 8 : 2;
      try {
        if (file.size > limit * 1024 * 1024) throw new Error("File exceeds " + limit + " MiB");
        extension_file(id, new Uint8Array(await file.arrayBuffer()));
      } catch (error) {
        extension_file(id, new Uint8Array(), String(error));
      }
    };
    extension.click();
  };
  await start(canvas, picker, folder, generation=>{cubeGeneration=generation;cubes.click();}, pickExtension, openRecent, openLink,
    (text, filename = "project.toml") => {
      const anchor = document.createElement("a");
      const type = ({"xyz":"chemical/x-xyz", "sdf":"chemical/x-mdl-sdfile", "mol":"chemical/x-mdl-molfile",
        "mol2":"chemical/x-mol2", "pdb":"chemical/x-pdb", "toml":"application/toml"})[filename.split(".").pop().toLowerCase()] ?? "text/plain";
      anchor.href = URL.createObjectURL(new Blob([text], {type}));
      anchor.download = filename;
      anchor.click();
      setTimeout(() => URL.revokeObjectURL(anchor.href), 1000);
    });
  document.querySelector("#status").hidden = true;
  canvas.dataset.ready = "true";
  navigator.serviceWorker?.register(new URL("./offline.js", document.baseURI)).catch(() => {});
  for (const input of [picker, folder]) {
    input.onchange = () => {
      const files = Array.from(input.files);
      input.value = "";
      if (!files.length) return;
      const name = input === folder ? files[0].webkitRelativePath.split("/")[0] : "";
      const entries = files.map(file => ({file, path: name ? file.webkitRelativePath.slice(name.length + 1) : file.name}));
      run(id => local(entries, name, id));
    };
  }
  canvas.addEventListener("dragover", event => event.preventDefault());
  canvas.addEventListener("drop", event => {
    event.preventDefault();
    const roots = Array.from(event.dataTransfer.items || [], item => item.webkitGetAsEntry?.()).filter(Boolean);
    const files = Array.from(event.dataTransfer.files);
    run(async id => {
      const entries = [];
      const folder = roots.length === 1 && roots[0].isDirectory ? roots[0].name : "";
      if (roots.length) {
        for (const entry of roots) await walk(entry, "", entries);
        if (folder) for (const entry of entries) entry.path = entry.path.slice(folder.length + 1);
      } else {
        for (const file of files) entries.push({file, path:file.name});
      }
      await local(entries, folder, id);
    });
  });
}
await main();
