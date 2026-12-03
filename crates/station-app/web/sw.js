// The app shell, cached at install and served from the cache when offline.
// Training itself needs the server — a review is a POST — but the shell,
// the card that is on the table and the stylesheet it wears do not.
//
// Network first, cache as the offline fallback. The assets carry no content
// version in their URL, so a cache-first answer is a deploy behind whenever
// the bytes changed without the URL changing — and a phone in a car has no
// hard-reload. The server sends `no-cache` on these paths, so the fetch is a
// revalidation rather than a download.
const CACHE = "flashcard-station-v5";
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
  // The agent pages, the API and the login are never cached: return early
  // and let the browser do its plain job.
  if (
    url.pathname.startsWith("/api") ||
    url.pathname.startsWith("/agents") ||
    url.pathname.startsWith("/auth")
  ) {
    return;
  }
  event.respondWith(
    fetch(request)
      .then((response) => {
        if (response.ok) {
          const copy = response.clone();
          caches.open(CACHE).then((cache) => cache.put(request, copy));
        }
        return response;
      })
      .catch(() =>
        caches.match(request).then((hit) => hit || Response.error()),
      ),
  );
});
