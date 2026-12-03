// The app shell, cached at install and served from the cache when offline.
// Training itself needs the server — a review is a POST — but the shell,
// the card that is on the table and the stylesheet it wears do not.
// The CACHE name moves with every release that changes anything it holds:
// a client's install fetches this file first, and a new name replaces the
// old cache wholesale rather than layering this deploy's assets on the
// last one's.
const CACHE = "flashcard-station-v4";
const SHELL = [
  "/",
  "/app",
  "/station_app.js",
  "/station_app_bg.wasm",
  "/style.css",
  "/manifest.webmanifest",
  "/icons/icon.svg",
  "/icons/back.svg",
];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(SHELL))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys.filter((key) => key !== CACHE).map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET") {
    return;
  }
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) {
    return;
  }
  // The agent pages and the API are never cached; the shell always is.
  if (url.pathname.startsWith("/api") || url.pathname.startsWith("/agents")) {
    return;
  }
  event.respondWith(
    caches.match(request).then((hit) => {
      if (hit) {
        return hit;
      }
      return fetch(request).then((response) => {
        if (response.ok && !url.pathname.startsWith("/auth")) {
          const copy = response.clone();
          caches.open(CACHE).then((cache) => cache.put(request, copy));
        }
        return response;
      });
    }),
  );
});
