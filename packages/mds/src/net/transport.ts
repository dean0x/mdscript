/**
 * The sender of the WASM backend: one request of a `need` step to one response of the
 * fetch state.
 *
 * The core makes each network decision. Before a send, this module asks the core
 * (`checkNetwork` of the WASM module) about the origin of the request, about its
 * method, about the origin of each secret, and, on Node, about each address of the name
 * lookup. It keeps no allow, method or address rule of its own. Each request is sent
 * once, with its method and its body bytes, and no sender follows a redirect.
 *
 * Two senders share one entry, {@link sendRequest}. The Node sender sends the user
 * agent of the core (`mds-fetch/<version>`, from the WASM `netLimits`). The fetch
 * sender sets none, so the browser sends its own, and a GET with no declared header
 * stays a simple cross-origin request.
 * - `fetch`, for the browser: no credentials, no cache, no referrer, no redirect.
 * - `node`, for the WASM backend on Node: `node:https` or `node:http` with a new
 *   agent for each request (no environment proxy, no kept connection), the bundled root
 *   certificates, and a name lookup that the core checks. The Node modules load only
 *   in this sender, with `import()`, so the browser entry can load this module.
 *
 * Each platform error becomes a failure kind of the state form. No platform error text
 * enters the state or a message.
 */
import type { FetchResponseJson, NetRequest, NetworkOptions, NetworkSecret, TransportFailureKind } from '../types.js';
import type { WasmNetLimits } from '../backend/contract.js';
import type { LookupFunction as NodeLookupFunction } from 'node:net';

/** The accept header of each request: the data formats of the core. */
const ACCEPT = 'application/json, application/yaml, text/plain';

/** The sender of a WASM backend. */
export type SenderKind = 'fetch' | 'node';

/** One address of a name lookup with `all: true`. */
export interface LookupAddress {
  readonly address: string;
  readonly family: number;
}

/** A name lookup with the form of `dns.lookup(hostname, { all: true }, callback)`. */
export type LookupFunction = (
  hostname: string,
  options: { all: true; verbatim: true },
  callback: (error: Error | null, addresses: readonly LookupAddress[]) => void,
) => void;

/**
 * The core calls and values of a sender: the WASM `checkNetwork`, and the limits and
 * the user agent of the WASM `netLimits`.
 */
export interface SenderCore {
  /** The WASM `checkNetwork`: `null` when each given check passes, else a failure kind. */
  checkNetwork(network: unknown, url?: string, address?: { ip: string; port: number }, method?: string): unknown;
  readonly limits: WasmNetLimits;
}

/** The sender of {@link sendRequest}, with the test-only replacements of the platform. */
export interface SendDeps {
  readonly core: SenderCore;
  readonly kind: SenderKind;
  /** Test only: the name lookup of the Node sender, in place of `dns.lookup`. */
  readonly lookup?: LookupFunction | undefined;
  /** Test only: the `fetch` of the fetch sender, in place of `globalThis.fetch`. */
  readonly fetch?: typeof fetch | undefined;
}

/** The time of the network clock in milliseconds: monotonic, for deadlines. */
export function now(): number {
  return performance.now();
}

/** The response of a request that got no HTTP answer. */
function failed(kind: TransportFailureKind): FetchResponseJson {
  return { failed: kind };
}

function timeLeft(deadline: number): number {
  return Math.floor(deadline - now());
}

/**
 * Send `request`, with the sender option `network` (no run key), before `deadline`
 * ({@link now} time) and with a body cap of `bodyCap` bytes. Gives the response of the
 * request in the state form. Call `onSend` when the request may reach the server.
 * A request with no time left before a send gets `timeout`.
 *
 * Before any lookup or connection, the core checks the URL against the allow list of
 * `network` (`origin-refused`) and the method against the method grant of `network`
 * (`method-refused`), the WHATWG parse of the URL must give the origin of the request
 * (`protocol`), and each secret header must have its secret in `network` for this
 * origin (`origin-refused`).
 */
export async function sendRequest(
  request: NetRequest,
  network: NetworkOptions,
  deadline: number,
  bodyCap: number,
  deps: SendDeps,
  onSend?: () => void,
): Promise<FetchResponseJson> {
  const sendDeadline = Math.min(deadline, now() + deps.core.limits.requestTimeoutMs);
  if (!(timeLeft(sendDeadline) > 0)) return failed('timeout');
  if (deps.core.checkNetwork(network, request.url) !== null) return failed('origin-refused');
  if (deps.core.checkNetwork(network, undefined, undefined, request.method) !== null) return failed('method-refused');
  const url = parsedUrl(request);
  if (url === undefined) return failed('protocol');
  const headers = requestHeaders(request, network, deps.core);
  if (headers === undefined) return failed('origin-refused');
  if (deps.kind === 'node') return nodeSend(request, url, network, headers, bodyCap, sendDeadline, deps, onSend);
  return fetchSend(request, headers, bodyCap, sendDeadline, deps.fetch ?? globalThis.fetch, onSend);
}

/**
 * The WHATWG parse of the URL of `request`, when it is an `http` or `https` URL with no
 * user part and the origin of the request. Else `undefined`.
 */
function parsedUrl(request: NetRequest): URL | undefined {
  let url: URL;
  try {
    url = new URL(request.url);
  } catch {
    return undefined;
  }
  const web = url.protocol === 'https:' || url.protocol === 'http:';
  if (!web || url.username !== '' || url.password !== '' || url.origin !== request.origin) return undefined;
  return url;
}

/** The secret `name` of `network`, when it is an own entry with a text value and origin. */
function ownSecret(network: NetworkOptions, name: string): NetworkSecret | undefined {
  const secrets = network.secrets;
  if (secrets === undefined || !Object.prototype.hasOwnProperty.call(secrets, name)) return undefined;
  const secret: unknown = secrets[name];
  if (secret === null || typeof secret !== 'object') return undefined;
  const { value, origin } = secret as Partial<Record<keyof NetworkSecret, unknown>>;
  return typeof value === 'string' && typeof origin === 'string' ? { value, origin } : undefined;
}

/**
 * The headers of `request` as `[name, value]` pairs, with the value of each secret
 * header filled from `network`. `undefined` when a secret is absent, or when the core
 * finds that the origin of the secret is not the origin of the request: then nothing
 * is sent.
 */
function requestHeaders(
  request: NetRequest,
  network: NetworkOptions,
  core: SenderCore,
): Array<[string, string]> | undefined {
  const headers: Array<[string, string]> = [];
  for (const header of request.headers) {
    if (!('secret' in header)) {
      headers.push([header.name, header.value]);
      continue;
    }
    const secret = ownSecret(network, header.secret);
    if (secret === undefined || core.checkNetwork({ allow: [secret.origin] }, request.url) !== null) {
      return undefined;
    }
    headers.push([header.name, header.prefix + secret.value]);
  }
  return headers;
}

/** The fixed headers that the request does not set, then the headers of the request. */
function withDefaults(
  defaults: ReadonlyArray<readonly [string, string]>,
  headers: ReadonlyArray<readonly [string, string]>,
): Array<[string, string]> {
  const named = new Set(headers.map(([name]) => name.toLowerCase()));
  return [
    ...defaults.filter(([name]) => !named.has(name)).map(([name, value]): [string, string] => [name, value]),
    ...headers.map(([name, value]): [string, string] => [name, value]),
  ];
}

/** A status that the state form takes: 100 to 599. */
function isStatus(status: number): boolean {
  return Number.isInteger(status) && status >= 100 && status <= 599;
}

// ---------------------------------------------------------------------------
// fetch sender
// ---------------------------------------------------------------------------

/** The base64 text (RFC 4648, with padding) of `bytes`, with no Node module. */
function base64Of(bytes: Uint8Array): string {
  const CHUNK = 0x8000;
  let binary = '';
  for (let start = 0; start < bytes.length; start += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(start, start + CHUNK));
  }
  return btoa(binary);
}

/**
 * The body of `response`, read to at most `cap` plus one byte, or the failure kind of
 * the read. The read ends at the end of the body, past the cap, or when `signal` ends
 * the request.
 */
async function fetchBody(
  response: Response,
  cap: number,
  signal: AbortSignal,
): Promise<Uint8Array | TransportFailureKind> {
  if (response.body === null) return new Uint8Array(0);
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    // Each read before the end gives one chunk; past cap + 1 non-empty chunks the body
    // is past the cap, so this bound ends the loop.
    for (let reads = 0; reads <= cap + 1; reads++) {
      const { done, value } = await reader.read();
      if (done) {
        const body = new Uint8Array(total);
        let offset = 0;
        for (const chunk of chunks) {
          body.set(chunk, offset);
          offset += chunk.byteLength;
        }
        return body;
      }
      total += value.byteLength;
      if (total > cap) {
        await reader.cancel().catch(() => undefined);
        return 'body-too-large';
      }
      chunks.push(value);
    }
  } catch {
    return signal.aborted ? 'timeout' : 'connect';
  }
  await reader.cancel().catch(() => undefined);
  return 'protocol';
}

/**
 * The fetch sender: the method and the body bytes of the request, no credentials, no
 * cache, no referrer, CORS mode, no redirect, and a signal that ends the request after
 * `deadline`. It sets no `user-agent`: the browser sends its own, so a GET with no
 * declared header stays a simple cross-origin request.
 */
async function fetchSend(
  request: NetRequest,
  headers: ReadonlyArray<readonly [string, string]>,
  bodyCap: number,
  deadline: number,
  fetchFunction: typeof fetch,
  onSend: (() => void) | undefined,
): Promise<FetchResponseJson> {
  // A copy on its own `ArrayBuffer`: the form that `fetch` takes as a body.
  const requestBody = request.body === null ? null : new Uint8Array(request.body);
  const requestHeaders = withDefaults([['accept', ACCEPT]], headers);
  const timeoutMs = timeLeft(deadline);
  if (timeoutMs <= 0) return failed('timeout');
  const signal = AbortSignal.timeout(timeoutMs);
  let response: Response;
  try {
    onSend?.();
    response = await fetchFunction(request.url, {
      method: request.method,
      ...(requestBody === null ? undefined : { body: requestBody }),
      headers: requestHeaders,
      credentials: 'omit',
      cache: 'no-store',
      referrerPolicy: 'no-referrer',
      mode: 'cors',
      redirect: 'error',
      signal,
    });
  } catch {
    return failed(signal.aborted ? 'timeout' : 'connect');
  }
  if (response.type === 'opaque' || response.type === 'opaqueredirect' || !isStatus(response.status)) {
    await response.body?.cancel().catch(() => undefined);
    return failed('protocol');
  }
  const responseHeaders: Array<[string, string]> = [];
  response.headers.forEach((value, name) => {
    responseHeaders.push([name, value]);
  });
  const body = await fetchBody(response, bodyCap, signal);
  if (typeof body === 'string') return failed(body);
  return { status: response.status, headers: responseHeaders, body: base64Of(body) };
}

// ---------------------------------------------------------------------------
// Node sender
// ---------------------------------------------------------------------------

/** The failure kind that a lookup refusal carries to the error handler of the request. */
const LOOKUP_FAILURE = Symbol('lookup failure');

/** A lookup error with the failure kind `kind`, and no text. */
function lookupError(kind: TransportFailureKind): Error {
  return Object.assign(new Error('lookup refused'), { [LOOKUP_FAILURE]: kind });
}

/** The host of a URL with no IPv6 brackets. */
function bareHost(hostname: string): string {
  return hostname.startsWith('[') && hostname.endsWith(']') ? hostname.slice(1, -1) : hostname;
}

/** The headers of a Node request: names in lower case, a repeated name as a list. */
function nodeHeaders(headers: ReadonlyArray<readonly [string, string]>): Record<string, string | string[]> {
  const out: Record<string, string | string[]> = Object.create(null) as Record<string, string | string[]>;
  for (const [rawName, value] of headers) {
    const name = rawName.toLowerCase();
    const known = out[name];
    if (known === undefined) out[name] = value;
    else out[name] = [...(Array.isArray(known) ? known : [known]), value];
  }
  return out;
}

/**
 * The checked name lookup of one Node request to `port`: one lookup, at most
 * `maxResolvedAddrs` addresses, each address checked by the core with `network`, and a
 * connection to the first address only. A second lookup, a lookup error, no address,
 * too many addresses or one refused address fails the request with a marked error.
 */
function checkedLookup(
  net: typeof import('node:net'),
  network: NetworkOptions,
  port: number,
  lookupFunction: LookupFunction,
  core: SenderCore,
): NodeLookupFunction {
  let lookups = 0;
  return (hostname, options, callback) => {
    // One lookup for each request: a second answer could name another address.
    lookups += 1;
    if (lookups > 1) {
      callback(lookupError('connect'), '');
      return;
    }
    lookupFunction(bareHost(hostname), { all: true, verbatim: true }, (error, answer) => {
      const addresses: readonly unknown[] = Array.isArray(answer) ? answer : [];
      if (error != null || addresses.length === 0 || addresses.length > core.limits.maxResolvedAddrs) {
        callback(lookupError('connect'), '');
        return;
      }
      // One refused address refuses the request: the answer named a refused range.
      const ips: string[] = [];
      for (const entry of addresses) {
        const ip: unknown = (entry as { address?: unknown } | null)?.address;
        if (typeof ip !== 'string' || net.isIP(ip) === 0 || core.checkNetwork(network, undefined, { ip, port }) !== null) {
          callback(lookupError('address-refused'), '');
          return;
        }
        ips.push(ip);
      }
      // The connection goes to the first checked address only.
      const first = ips[0] as string;
      const family = net.isIP(first);
      if (options.all === true) callback(null, [{ address: first, family }]);
      else callback(null, first, family);
    });
  };
}

/**
 * Read the answer `response` of a Node request into the state form, with a body cap of
 * `bodyCap` bytes, and give the result to `finish`. `errorKind` gives the failure kind
 * of a read error, and `timedOut` tells whether the timer of the request fired.
 */
function readNodeResponse(
  response: import('node:http').IncomingMessage,
  bodyCap: number,
  finish: (response: FetchResponseJson) => void,
  errorKind: (error: unknown) => TransportFailureKind,
  timedOut: () => boolean,
): void {
  const status = response.statusCode ?? 0;
  if (!isStatus(status)) {
    finish(failed('protocol'));
    return;
  }
  const raw = response.rawHeaders;
  const responseHeaders: Array<[string, string]> = [];
  for (let index = 0; index + 1 < raw.length; index += 2) {
    responseHeaders.push([(raw[index] as string).toLowerCase(), raw[index + 1] as string]);
  }
  const chunks: Buffer[] = [];
  let total = 0;
  response.on('data', (chunk: Buffer) => {
    total += chunk.length;
    if (total > bodyCap) {
      finish(failed('body-too-large'));
      return;
    }
    chunks.push(chunk);
  });
  response.on('end', () => {
    finish({ status, headers: responseHeaders, body: Buffer.concat(chunks, total).toString('base64') });
  });
  response.on('error', (error) => finish(failed(errorKind(error))));
  response.on('close', () => {
    if (!response.complete) finish(failed(timedOut() ? 'timeout' : 'connect'));
  });
}

/** Options for the Node agent of one request. */
export function nodeAgentOptions(): import('node:http').AgentOptions {
  return { keepAlive: false };
}

/**
 * The Node sender: one request on a new agent, with the checked lookup, the bundled
 * root certificates, TLS 1.2 or later, the header cap of the core and a timer for
 * `deadline`. It writes the request after the connection is ready. It adds
 * `content-length` for a body and sends 3xx answers to the core.
 */
async function nodeSend(
  request: NetRequest,
  url: URL,
  network: NetworkOptions,
  headers: ReadonlyArray<readonly [string, string]>,
  bodyCap: number,
  deadline: number,
  deps: SendDeps,
  onSend: (() => void) | undefined,
): Promise<FetchResponseJson> {
  const secure = url.protocol === 'https:';
  const host = bareHost(url.hostname);
  const port = url.port === '' ? (secure ? 443 : 80) : Number(url.port);
  const net = await import('node:net');
  // Node opens an IP address with no lookup, so the core checks it here.
  if (net.isIP(host) !== 0 && deps.core.checkNetwork(network, undefined, { ip: host, port }) !== null) {
    return failed('address-refused');
  }
  const { maxResponseHeaderBytes, userAgent } = deps.core.limits;
  const lookupFunction: LookupFunction = deps.lookup ?? ((await import('node:dns')).lookup as LookupFunction);
  const lookup = checkedLookup(net, network, port, lookupFunction, deps.core);

  const http = secure ? await import('node:https') : await import('node:http');
  const tlsOptions = secure
    ? { ca: [...(await import('node:tls')).rootCertificates], rejectUnauthorized: true, minVersion: 'TLSv1.2' as const }
    : {};
  const body = request.body;
  const requestHeaderList = withDefaults(
    [
      ['accept', ACCEPT],
      ['accept-encoding', 'identity'],
      ['user-agent', userAgent],
    ],
    headers,
  );
  if (body !== null) requestHeaderList.push(['content-length', String(body.byteLength)]);
  const timeoutMs = timeLeft(deadline);
  if (timeoutMs <= 0) return failed('timeout');
  const agent = new http.Agent(nodeAgentOptions());

  return new Promise<FetchResponseJson>((resolve) => {
    let settled = false;
    let timedOut = false;
    let connected = false;
    let handshaken = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let clientRequest: import('node:http').ClientRequest | undefined;
    const finish = (response: FetchResponseJson): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clientRequest?.destroy();
      agent.destroy();
      resolve(response);
    };
    const errorKind = (error: unknown): TransportFailureKind => {
      if (timedOut) return 'timeout';
      const marked: unknown = (error as { [LOOKUP_FAILURE]?: unknown } | null)?.[LOOKUP_FAILURE];
      if (typeof marked === 'string') return marked as TransportFailureKind;
      const code: unknown = (error as { code?: unknown } | null)?.code;
      if (code === 'HPE_HEADER_OVERFLOW') return 'headers-too-large';
      if (typeof code === 'string' && code.startsWith('HPE_')) return 'protocol';
      if (secure && connected && !handshaken) return 'tls';
      return 'connect';
    };

    try {
      // autoSelectFamily goes on to the connect of the agent: one address, one attempt.
      const options: import('node:https').RequestOptions & { autoSelectFamily: boolean } = {
        method: request.method,
        hostname: host,
        port,
        path: `${url.pathname}${url.search}`,
        headers: nodeHeaders(requestHeaderList),
        agent,
        lookup,
        autoSelectFamily: false,
        maxHeaderSize: maxResponseHeaderBytes,
        insecureHTTPParser: false,
        ...tlsOptions,
      };
      clientRequest = http.request(options);
    } catch {
      finish(failed('connect'));
      return;
    }
    const sent = clientRequest;
    const timeout = (): void => {
      timedOut = true;
      finish(failed('timeout'));
    };
    const writeRequest = (): void => {
      if (settled) return;
      if (timeLeft(deadline) <= 0) {
        timeout();
        return;
      }
      onSend?.();
      try {
        if (body === null) sent.end();
        else sent.end(body);
      } catch (error) {
        finish(failed(errorKind(error)));
      }
    };
    timer = setTimeout(timeout, timeoutMs);
    sent.on('socket', (socket) => {
      if (secure) {
        socket.once('connect', () => { connected = true; });
        socket.once('secureConnect', () => {
          handshaken = true;
          writeRequest();
        });
      } else if (socket.connecting) {
        socket.once('connect', writeRequest);
      } else if (!socket.destroyed) {
        writeRequest();
      }
    });
    sent.on('error', (error) => finish(failed(errorKind(error))));
    sent.on('response', (response) => readNodeResponse(response, bodyCap, finish, errorKind, () => timedOut));
  });
}
