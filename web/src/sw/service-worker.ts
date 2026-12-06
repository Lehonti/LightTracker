// Build (src/integrations/offline.ts) strips types and prepends PRECACHE, VERSION, PRODUCT_NAME to emit sw.js.

interface PrecacheEntry {
  // Relative to worker scope.
  readonly url: string;
  readonly integrity: string;
}

declare const PRECACHE: readonly PrecacheEntry[];
declare const VERSION: string;
declare const PRODUCT_NAME: string;
declare const self: ServiceWorkerGlobalScope;

const SCOPE = new URL(self.registration.scope);
// CacheStorage is origin-wide (shared across GitHub Pages repos); prefix with product + scope pathname.
const OWN_CACHES = `${PRODUCT_NAME} ${SCOPE.pathname} `;
const CACHE = `${OWN_CACHES}${VERSION}`;

async function install(): Promise<void> {
  const cache = await caches.open(CACHE);
  await Promise.all(
    PRECACHE.map(async (entry) => {
      const url = new URL(entry.url, SCOPE);
      // Bypass HTTP cache and enforce SRI so stale CDN assets fail install rather than mixing builds.
      const response = await fetch(url, { cache: 'reload', integrity: entry.integrity });
      if (!response.ok) throw new Error(`precache: ${url.href} answered ${response.status}`);
      await cache.put(url, response);
    }),
  );
}

// Delete stale caches on activate; never delete CACHE on failed install because sw.js-only builds reuse VERSION.
async function activate(): Promise<void> {
  const names = await caches.keys();
  await Promise.all(names.filter((name) => name.startsWith(OWN_CACHES) && name !== CACHE).map((name) => caches.delete(name)));
  await self.clients.claim();
}

async function answer(request: Request, url: URL): Promise<Response> {
  const cache = await caches.open(CACHE);
  const file = new URL(url.pathname.endsWith('/') ? `${url.pathname}index.html` : url.pathname, url.origin);
  return (await cache.match(file)) ?? fetch(request);
}

// Do not call skipWaiting here; updates wait for a page 'apply' message so playback is not interrupted.
self.addEventListener('install', (event) => { event.waitUntil(install()); });
self.addEventListener('activate', (event) => { event.waitUntil(activate()); });
self.addEventListener('fetch', (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== 'GET' || url.origin !== SCOPE.origin || !url.pathname.startsWith(SCOPE.pathname)) return;
  event.respondWith(answer(request, url));
});
self.addEventListener('message', (event) => {
  const data: unknown = event.data;
  if (typeof data === 'object' && data !== null && 'kind' in data && data.kind === 'apply') {
    event.waitUntil(self.skipWaiting());
  }
});

// Keeps declarations file-scoped in TS while stripping away so built sw.js stays a classic script.
export type {};
