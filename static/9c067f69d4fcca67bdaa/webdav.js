function headers(access) {
  if (!access.user && !access.password) return {};
  const pair = new TextEncoder().encode(access.user + ":" + access.password);
  return {Authorization: "Basic " + btoa(Array.from(pair, byte => String.fromCharCode(byte)).join(""))};
}

// A navigation can download a public archive even when the DAV server does not
// permit cross-origin reads. Never put the Basic auth credentials in this URL.
export function archiveUrl(link) {
  const url = new URL(link);
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password ||
      url.pathname.split("/").includes("remote.php")) return null;
  const share = url.pathname.match(/^(.*\/s\/[a-zA-Z0-9_-]+)(?:\/download)?\/?$/);
  if (!share) return null;
  url.pathname = share[1] + "/download";
  url.search = url.hash = "";
  return url.href;
}

function request(access, url, options) {
  // Never forward the supplied credentials through redirects or to a listing-provided origin.
  if (url.origin !== access.url.origin || url.username || url.password ||
      !url.pathname.startsWith(access.url.pathname)) {
    throw new Error("WebDAV returned a path outside the selected folder.");
  }
  return fetch(url, {...options, signal:AbortSignal.timeout(60000), redirect:"error", credentials:"omit", referrerPolicy:"no-referrer",
    headers:{...headers(access), ...options.headers}});
}

function dav(element, tag) {
  return Array.from(element.getElementsByTagNameNS("DAV:", tag));
}

function parseListing(xml, base, folder) {
  const doc = new DOMParser().parseFromString(xml, "application/xml");
  if (doc.documentElement.localName !== "multistatus" || doc.documentElement.namespaceURI !== "DAV:") {
    throw new Error("The server did not return a WebDAV listing.");
  }
  const entries = [];
  for (const response of dav(doc, "response")) {
    const href = dav(response, "href")[0]?.textContent;
    if (!href) continue;
    let url, parts;
    try {
      url = new URL(href.trim(), folder);
      if (url.origin !== base.origin || url.username || url.password || url.search || url.hash) continue;
      // Servers can re-encode paths (e.g. '+' vs '%2B'). Compare components
      // after decoding, retaining the original base for subsequent requests.
      const root = base.pathname.slice(0, -1).split("/").map(decodeURIComponent);
      const path = url.pathname.replace(/\/$/, "").split("/").map(decodeURIComponent);
      if (path.length <= root.length || root.some((p, i) => path[i] !== p)) continue;
      parts = path.slice(root.length);
    } catch { continue; }
    if (parts.some(p => !p || p === "." || p === ".." || /[\\/\0]/.test(p))) continue;
    const properties = dav(response, "propstat")
      .filter(stat => /\s2\d\d(?:\s|$)/.test(dav(stat, "status")[0]?.textContent || ""))
      .flatMap(stat => dav(stat, "prop"));
    if (!properties.length) continue;
    const property = name => properties.flatMap(prop => dav(prop, name))[0];
    const sizeText = property("getcontentlength")?.textContent;
    const size = sizeText && /^\d+$/.test(sizeText.trim()) ? Number(sizeText) : null;
    const modified = property("getlastmodified")?.textContent;
    entries.push({path:parts.join("/"), size, folder:Boolean(property("collection")),
      version:property("getetag")?.textContent || (modified && modified + "/" + size) || ""});
  }
  return entries;
}

function fileUrl(access, path, folder = false) {
  return new URL(path.split("/").map(encodeURIComponent).join("/") + (folder ? "/" : ""), access.url);
}

export async function listRemote(access) {
  const folders = [access.url], visited = new Set(), files = new Map();
  while (folders.length) {
    const folder = folders.pop();
    if (visited.has(folder.href)) continue;
    visited.add(folder.href);
    const response = await request(access, folder, {method:"PROPFIND", headers:{Depth:"1", "Content-Type":"application/xml"},
      body:'<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/><d:getlastmodified/></d:prop></d:propfind>'});
    if (response.status === 401 || response.status === 403) {
      throw new Error("WebDAV denied access. Check the link, user name and password (HTTP " + response.status + ").");
    }
    if (!response.ok) throw new Error("WebDAV listing failed (HTTP " + response.status + ").");
    for (const entry of parseListing(await response.text(), access.url, folder)) {
      if (entry.folder) folders.push(fileUrl(access, entry.path, true));
      else files.set(entry.path, entry);
    }
  }
  return Array.from(files.values());
}

export async function readRemote(access, entry, length) {
  if (entry.size === 0) return new ArrayBuffer(0);
  const partial = length !== undefined && (entry.size == null || entry.size > length);
  const response = await request(access, fileUrl(access, entry.path), {
    headers: partial ? {Range:"bytes=0-" + (length - 1)} : {}
  });
  if (partial && response.status === 416 && response.headers.get("content-range") === "bytes */0") {
    entry.size = 0;
    return new ArrayBuffer(0);
  }
  if (!response.ok) throw new Error(entry.path + " (HTTP " + response.status + ")");
  if (!partial) {
    const bytes = await response.arrayBuffer();
    if (entry.size != null && entry.size !== bytes.byteLength) throw new Error(entry.path + " changed. Reopen the link.");
    entry.size = bytes.byteLength;
    return bytes;
  }
  const range = response.headers.get("content-range")?.match(/^bytes 0-\d+\/(\d+)$/i);
  const size = response.headers.get("content-length");
  if (range) entry.size = Number(range[1]);
  else if (response.status === 200 && entry.size == null && size !== null &&
      response.headers.get("content-encoding") == null) entry.size = Number(size);
  // Stop even if Range was ignored; indexing should never buffer an entire trajectory.
  const reader = response.body.getReader();
  const head = new Uint8Array(length);
  let count = 0;
  try {
    while (count < length) {
      const {done, value} = await reader.read();
      if (done) break;
      const part = value.subarray(0, length - count);
      head.set(part, count);
      count += part.length;
    }
  } finally {
    await reader.cancel();
  }
  if (entry.size == null && count < length) entry.size = count;
  return head.buffer.slice(0, count);
}
