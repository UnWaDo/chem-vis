const ASSETS = [
    "static/3362739357d783eb22c2/browser.js",
    "static/3362739357d783eb22c2/molviz_web.js",
    "static/3362739357d783eb22c2/molviz_web_bg.wasm",
    "static/3362739357d783eb22c2/webdav.js",
];
// The build prepends ASSETS, the exact files of this release.
const prefix = "molviz-shell:" + self.registration.scope + ":";
const cacheName = prefix + ASSETS[0];
const index = new URL("index.html", self.registration.scope).href;
const assets = new Set(ASSETS.map(path => new URL(path, self.registration.scope).href));

self.addEventListener("install", event => {
  event.waitUntil((async () => {
    const cache = await caches.open(cacheName);
    const page = await fetch(index, {cache:"reload"});
    if (!page.ok || !(await page.clone().text()).includes(ASSETS[0].split("/").slice(0, 2).join("/") + "/")) {
      throw new Error("The site changed while caching this release.");
    }
    await cache.addAll([...assets]);
    await cache.put(index, page);
  })());
});

self.addEventListener("activate", event => {
  event.waitUntil((async () => {
    for (const name of await caches.keys()) {
      if (name.startsWith(prefix) && name !== cacheName) await caches.delete(name);
    }
    await self.clients.claim();
  })());
});

self.addEventListener("fetch", event => {
  const req = event.request;
  if (req.method !== "GET") return;
  if (assets.has(req.url)) {
    event.respondWith(caches.open(cacheName).then(async cache => await cache.match(req) || fetch(req)));
  } else if (req.mode === "navigate" && [self.registration.scope, index].includes(req.url.split("?")[0])) {
    event.respondWith(fetch(req).catch(async () => (await caches.open(cacheName)).match(index)));
  }
});
