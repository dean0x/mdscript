/**
 * The request objects of a `need` step.
 *
 * A request holds the expanded URL, the headers and the body that the sender needs.
 * Only the sender reads them: `JSON.stringify`, `util.inspect` and a spread of a
 * request give the template form only (`id`, `method`, `template`, `origin`).
 *
 * This module imports no Node module, so the browser entry can load it: the Node
 * `inspect` hook is a registered symbol, and Node finds it with no import here, and the
 * body decoder uses `atob`, not `Buffer`.
 */
import type { NetRequest, NetRequestHeader, NetRequestTemplate } from '../types.js';
import { makeShapeError } from '../backend/contract.js';

/** The symbol of the Node `util.inspect` hook of an object. */
const INSPECT_HOOK = Symbol.for('nodejs.util.inspect.custom');

/** A request ID: 64 lower-case hex digits. */
const REQUEST_ID = /^[0-9a-f]{64}$/;

/** The method names of the need form, in upper case. */
const METHODS: ReadonlySet<string> = new Set(['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS']);

/** RFC 4648 base64 text with padding, the body form of the need form. */
const BASE64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

/** A value that has the template form of a request. */
interface HasTemplateForm {
  toJSON(): NetRequestTemplate;
}

/** The `inspect` hook of a request: the template form, as `toJSON` gives it. */
function inspectRequest(this: HasTemplateForm): NetRequestTemplate {
  return this.toJSON();
}

/** The `toJSON` of a request of the WASM backend: the template form. */
function templateForm(this: NetRequest): NetRequestTemplate {
  return { id: this.id, method: this.method, template: this.template, origin: this.origin };
}

/** The prototype of each request of the WASM backend. */
const REQUEST_PROTOTYPE: object = Object.freeze(
  Object.create(Object.prototype, {
    toJSON: { value: templateForm },
    [INSPECT_HOOK]: { value: inspectRequest },
  }),
);

/**
 * Add the template-form `inspect` hook to `prototype`, the prototype of the request
 * class of the native addon, once. Its `toJSON` already gives the template form, and
 * its `url`, `headers` and `body` getters are not enumerable.
 */
export function addInspectHook(prototype: object): void {
  if (Object.prototype.hasOwnProperty.call(prototype, INSPECT_HOOK)) return;
  Object.defineProperty(prototype, INSPECT_HOOK, { value: inspectRequest });
}

/** The text field `key` of the request value `raw`. */
function textField(raw: Readonly<Record<string, unknown>>, key: string): string {
  const value = raw[key];
  if (typeof value !== 'string') throw makeShapeError('request', `"${key}" must be a string`);
  return value;
}

/** The header value `raw` of a request: a text header or a secret header descriptor. */
function header(raw: unknown): NetRequestHeader {
  if (raw === null || typeof raw !== 'object') throw makeShapeError('request', 'a header must be an object');
  const fields = raw as Readonly<Record<string, unknown>>;
  const name = textField(fields, 'name');
  if ('secret' in fields) {
    return Object.freeze({ name, secret: textField(fields, 'secret'), prefix: textField(fields, 'prefix') });
  }
  return Object.freeze({ name, value: textField(fields, 'value') });
}

/**
 * The bytes of the base64 body text `text`, at most `cap` bytes. The length check runs
 * before the decode, and the copy loop is bounded by the decoded length.
 */
function bodyBytes(text: string, cap: number): Uint8Array {
  if (text.length > Math.ceil(cap / 3) * 4 || !BASE64.test(text)) {
    throw makeShapeError('request', `"body" must be base64 text of at most ${cap} bytes`);
  }
  const binary = atob(text);
  if (binary.length > cap) throw makeShapeError('request', `"body" must be base64 text of at most ${cap} bytes`);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

/**
 * The request object of `raw`, one request of the need form of the WASM backend:
 * `{ id, method, url, template, origin, headers }`, and `body` (base64 text) for a
 * request with a body. The object is frozen. Its own enumerable properties are `id`,
 * `method`, `template` and `origin`; `url`, `headers` and `body` (a `Uint8Array`, or
 * `null` with no `body` key) are not enumerable. `bodyCap` gives the cap of one request
 * body (`maxRequestBodyBytes` of `netLimits`); only a request with a body calls it.
 *
 * Throws `mds::invalid_backend_result` for a value of another shape. The message names
 * the field only, never its value.
 */
export function wasmRequest(raw: unknown, bodyCap: () => number): NetRequest {
  if (raw === null || typeof raw !== 'object') throw makeShapeError('request', 'a request must be an object');
  const fields = raw as Readonly<Record<string, unknown>>;
  const id = textField(fields, 'id');
  if (!REQUEST_ID.test(id)) throw makeShapeError('request', '"id" must be 64 lower-case hex digits');
  const method = textField(fields, 'method');
  if (!METHODS.has(method)) throw makeShapeError('request', '"method" must be a method name in upper case');
  const headers = fields['headers'];
  if (!Array.isArray(headers)) throw makeShapeError('request', '"headers" must be an array');
  const body = Object.prototype.hasOwnProperty.call(fields, 'body')
    ? bodyBytes(textField(fields, 'body'), bodyCap())
    : null;

  const request: unknown = Object.create(REQUEST_PROTOTYPE, {
    id: { value: id, enumerable: true },
    method: { value: method, enumerable: true },
    template: { value: textField(fields, 'template'), enumerable: true },
    origin: { value: textField(fields, 'origin'), enumerable: true },
    url: { value: textField(fields, 'url') },
    headers: { value: Object.freeze(headers.map(header)) },
    // Each read gives a new copy, as the napi getter does: a change to one copy does
    // not change what the request sends.
    body: { get: () => (body === null ? null : body.slice()) },
  });
  return Object.freeze(request as NetRequest);
}
