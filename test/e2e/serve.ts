import { createReadStream, statSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import { extname, join, normalize, sep } from 'node:path';

const TYPES: Readonly<Record<string, string>> = {
  '.html': 'text/html; charset=utf-8',
  // Service workers require a JavaScript MIME type.
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.woff2': 'font/woff2',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.webmanifest': 'application/manifest+json',
  '.json': 'application/json',
  '.wasm': 'application/wasm',
};

export interface Host {
  readonly server: Server;
  readonly site: string;
}

// Serves `folder` at `base` on 127.0.0.1:0, optionally delaying .woff2 to test font-swap layout shift.
export function serve(folder: string, base: string, fontDelayMs: number): Promise<Host> {
  const root = folder.endsWith(sep) ? folder : `${folder}${sep}`;
  const server = createServer((request, response) => {
    const path = decodeURIComponent(new URL(request.url ?? '/', 'http://local').pathname);
    if (!path.startsWith(base)) {
      response.writeHead(404).end();
      return;
    }
    let file = normalize(join(root, path.slice(base.length)));
    if (!file.startsWith(root) && `${file}${sep}` !== root) {
      response.writeHead(403).end();
      return;
    }
    try {
      if (statSync(file).isDirectory()) file = join(file, 'index.html');
      statSync(file);
    } catch {
      response.writeHead(404).end();
      return;
    }
    const found = file;
    const send = (): void => {
      response.writeHead(200, { 'content-type': TYPES[extname(found)] ?? 'application/octet-stream' });
      createReadStream(found).pipe(response);
    };
    if (extname(found) === '.woff2' && fontDelayMs > 0) setTimeout(send, fontDelayMs);
    else send();
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      if (address === null || typeof address === 'string') throw new Error('the server has no port');
      resolve({ server, site: `http://127.0.0.1:${address.port}${base}` });
    });
  });
}
