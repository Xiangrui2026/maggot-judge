// Serve the production build over loopback, proxy to a development-only Judge.
import { createServer, request } from 'node:http';
import { readFile } from 'node:fs/promises';
import { join, extname, resolve, sep } from 'node:path';
const root = resolve('dist/judge/browser');
const types = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.mjs': 'text/javascript',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
  '.woff2': 'font/woff2',
};
const caddy = await readFile('../deploy/Caddyfile', 'utf8');
const csp = caddy.match(/Content-Security-Policy "([^"]+)"/)?.[1];
if (!csp) throw new Error('Production content security policy missing');
createServer(async (req, res) => {
  if (req.url.startsWith('/api/')) {
    const r = request(
      { host: '127.0.0.1', port: 8090, path: req.url, method: req.method, headers: req.headers },
      (reply) => {
        res.writeHead(reply.statusCode, reply.headers);
        reply.pipe(res);
      }
    );
    res.on('close', () => r.destroy());
    r.on('error', () => {
      if (res.destroyed) return;
      if (res.headersSent) return res.destroy();
      res.writeHead(502);
      res.end();
    });
    req.pipe(r);
    return;
  }
  let path = join(root, req.url.split('?')[0]);
  if (!extname(path)) path = join(root, 'index.html');
  if (!path.startsWith(root + sep)) {
    res.writeHead(404);
    res.end();
    return;
  }
  try {
    res.setHeader('Content-Security-Policy', csp);
    const content = await readFile(path);
    res.setHeader('Content-Type', types[extname(path)] || 'application/octet-stream');
    res.end(content);
  } catch {
    res.writeHead(404);
    res.end();
  }
}).listen(4271, '127.0.0.1');
