import { createReadStream } from 'node:fs';
import { readFile, realpath, stat } from 'node:fs/promises';
import { createServer } from 'node:http';
import { dirname, extname, isAbsolute, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { apiOrigin, portFromEnv } from '../../scripts/local-runtime.mjs';

const webRoot = dirname(fileURLToPath(import.meta.url));
const threeRoot = join(webRoot, '../../node_modules/three');
const usdRoot = join(webRoot, '../../node_modules/@huggingface/usd-web-viewer');
const port = portFromEnv('WEB_PORT', 4173);
const host = process.env.WEB_HOST || '127.0.0.1';
const index = (await readFile(join(webRoot, 'index.html'), 'utf8'))
  .replace(/(<meta name="api-base" content=")[^"]*(")/, `$1${apiOrigin()}$2`);
const mimeTypes = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg', '.webm': 'video/webm', '.mp4': 'video/mp4',
  '.wasm': 'application/wasm',
};

function findRoot(pathname) {
  if (pathname.startsWith('/vendor/usd/')) {
    const file = pathname.slice('/vendor/usd/'.length);
    if (['LICENSE', 'THIRD_PARTY_LICENSES'].includes(file)) return [usdRoot, file];
    return /^(esm|wasm)\/[a-zA-Z0-9_.-]+\.(js|wasm)$/.test(file) ? [join(usdRoot, 'dist'), file] : null;
  }
  if (pathname.startsWith('/vendor/three/')) {
    const file = pathname.slice('/vendor/three/'.length);
    return file === 'LICENSE' || /^(build|examples\/jsm)\/[a-zA-Z0-9_./-]+\.js$/.test(file)
      ? [threeRoot, file] : null;
  }
  return [webRoot, pathname.slice(1)];
}

const server = createServer(async (request, response) => {
  if (!['GET', 'HEAD'].includes(request.method)) {
    response.writeHead(405, { allow: 'GET, HEAD' }).end();
    return;
  }
  let pathname;
  try {
    if (!request.url?.startsWith('/') || request.url.startsWith('//')) throw new Error('Invalid request target');
    pathname = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
  } catch {
    response.writeHead(400).end();
    return;
  }
  if (/[/]\.($|[^/])|[\\\u0000]/.test(pathname)) {
    response.writeHead(404).end();
    return;
  }
  const headers = { 'cache-control': 'no-store', 'x-content-type-options': 'nosniff' };
  if (pathname === '/' || pathname === '/index.html') {
    response.writeHead(200, { ...headers, 'content-type': mimeTypes['.html'], 'content-length': Buffer.byteLength(index) });
    response.end(request.method === 'HEAD' ? undefined : index);
    return;
  }
  const target = findRoot(pathname);
  if (!target) {
    response.writeHead(404).end();
    return;
  }
  try {
    const root = await realpath(target[0]);
    const file = await realpath(join(root, target[1]));
    const name = relative(root, file);
    const info = await stat(file);
    if (!name || name === '..' || name.startsWith(`..${sep}`) || isAbsolute(name) || !info.isFile()) {
      response.writeHead(404).end();
      return;
    }
    response.writeHead(200, {
      ...headers, 'content-type': mimeTypes[extname(file).toLowerCase()] || 'text/plain; charset=utf-8',
      'content-length': info.size,
    });
    if (request.method === 'HEAD') response.end();
    else createReadStream(file).on('error', () => response.destroy()).pipe(response);
  } catch {
    if (response.headersSent) response.destroy();
    else response.writeHead(404).end();
  }
});

server.listen(port, host, () => console.log(`OpenPhysicalAI Web: http://${host}:${port}`));
