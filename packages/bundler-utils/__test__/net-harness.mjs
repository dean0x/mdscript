/**
 * Shared helpers of the network tests of bundler-utils and the four adapters (#405): a
 * listener that counts its connections and keeps the method and the path of each
 * request, a project root in a temp directory, and the POST template with its grant.
 *
 * Each listener binds 127.0.0.1:0 in the process of the test, so a test that starts a
 * child must start it asynchronously. The caller closes each listener and removes each
 * directory, in a `finally` block or `t.after`.
 */
import http from 'node:http';
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

/** The end of the message of an effect method in a repeated build with no separate grant. */
export const REPEATED_REFUSAL =
  'repeated-build: an effect method in a repeated build needs its separate grant';

/** Answer with HTTP `status` and the body `text`. */
export function reply(res, text = '{"n": 1}', status = 200) {
  res.writeHead(status, { 'content-length': Buffer.byteLength(text), connection: 'close' });
  res.end(text);
}

/**
 * An HTTP listener on 127.0.0.1:0 that counts its connections and keeps the path and the
 * method of each request. `handle` answers each request after the end of its body; the
 * request body is discarded.
 *
 * The listener reads the full body before the answer. An answer with `connection: close`
 * closes the socket. If body bytes are still unread at that time, Windows resets the
 * connection, and the client can lose the answer ("the connection failed", #547).
 */
export async function listen(handle = (_req, res) => reply(res)) {
  const paths = [];
  const methods = [];
  const server = http.createServer((req, res) => {
    paths.push(req.url);
    methods.push(req.method);
    req.on('end', () => handle(req, res));
    req.resume();
  });
  let connections = 0;
  const sockets = new Set();
  server.on('connection', (socket) => {
    connections += 1;
    sockets.add(socket);
    socket.on('error', () => {});
    socket.on('close', () => sockets.delete(socket));
  });
  await new Promise((resolveListen) => server.listen(0, '127.0.0.1', resolveListen));
  const { port } = server.address();
  return {
    port,
    paths,
    origin: `http://127.0.0.1:${port}`,
    connections: () => connections,
    /** The count of the POST requests. */
    posts: () => methods.filter((method) => method === 'POST').length,
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolveClose) => server.close(resolveClose));
    },
  };
}

/** A project root (`.mdsroot`) with `files` (relative path to text), removed by the caller. */
export function project(files) {
  // The OS form of the path, as both backends give it (see data-deps.spec.mjs).
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), 'mds-bundler-net-')));
  writeFileSync(join(dir, '.mdsroot'), '');
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, name)), { recursive: true });
    writeFileSync(join(dir, name), text);
  }
  return dir;
}

/**
 * One POST entry `a` at `url` with a fixed JSON body, rendered as `{{a.n}}` and then
 * `tail`. A change of `tail` changes the template and not the request.
 */
export const postEntry = (url, tail = '') =>
  `---\ndata:\n  a:\n    url: "${url}"\n    method: POST\n    body: {note: fixed}\n---\n{{a.n}}${tail}\n`;

/** The grant of a POST to `origin`; with `repeated`, also the separate grant of a repeated build. */
export const postNetwork = (origin, repeated = false) => ({
  allow: [origin],
  allowMethods: ['POST'],
  ...(repeated ? { allowRepeatedMethods: true } : {}),
});

/** The emitted module text of a default export string `text` (the JS escape of a newline). */
export const exportOf = (text) => `export default "${text.replaceAll('\n', '\\n')}";`;
