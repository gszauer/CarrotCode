// Carrot Code V4 has no service worker. Browsers that ran V3 still have its worker; on their next visit they fetch
// this file, which replaces it, deletes its caches and unregisters, so every page then loads straight from the site.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.map((key) => caches.delete(key))))
      .then(() => self.registration.unregister())
  );
});
