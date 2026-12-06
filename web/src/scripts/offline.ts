import { logOnce } from './log.ts';

const APPLY = { kind: 'apply' } as const;

function offerUpdates(registration: ServiceWorkerRegistration, onUpdate: (apply: () => void) => void, onReplaced: () => void): void {
  const workers = navigator.serviceWorker;
  let offered = false;
  let applying = false;
  let replaced = false;
  let controller = workers.controller;
  workers.addEventListener('controllerchange', () => {
    const before = controller;
    controller = workers.controller;
    // Ignore initial controller claim and our own apply reload.
    if (before === null || applying || replaced) return;
    replaced = true;
    onReplaced();
  });
  const offer = (): void => {
    if (offered || registration.waiting === null || workers.controller === null) return;
    offered = true;
    onUpdate(() => {
      const waiting = registration.waiting;
      // Another tab may have already activated the waiting worker.
      if (waiting === null) {
        location.reload();
        return;
      }
      applying = true;
      workers.addEventListener('controllerchange', () => { location.reload(); }, { once: true });
      waiting.postMessage(APPLY);
    });
  };
  offer();
  registration.addEventListener('updatefound', () => {
    const installing = registration.installing;
    installing?.addEventListener('statechange', () => { if (installing.state === 'installed') offer(); });
  });
}

export function registerOffline(onUpdate: (apply: () => void) => void, onReplaced: () => void): void {
  // lib.dom types serviceWorker as non-optional, but insecure contexts leave it undefined.
  if (!import.meta.env.PROD || (navigator.serviceWorker as ServiceWorkerContainer | undefined) === undefined) return;
  const base = import.meta.env.BASE_URL;
  navigator.serviceWorker.register(`${base}sw.js`, { scope: base }).then(
    (registration) => { offerUpdates(registration, onUpdate, onReplaced); },
    (error: unknown) => { logOnce('offline use unavailable', error); },
  );
}
