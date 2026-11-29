/**
 * The request objects of a `need` step.
 *
 * A request holds the expanded URL and the headers that the sender needs. Only the
 * sender reads them: `JSON.stringify`, `util.inspect` and a spread of a request give
 * the template form only (`id`, `method`, `template`, `origin`).
 *
 * This module imports no Node module, so the browser entry can load it: the Node
 * `inspect` hook is a registered symbol, and Node finds it with no import here.
 */
import type { NetRequest, NetRequestHeader, NetRequestTemplate } from '../types.js';
import { makeShapeError } from '../backend/contract.js';

/** The symbol of the Node `util.inspect` hook of an object. */
const INSPECT_HOOK = Symbol.for('nodejs.util.inspect.custom');

/** A request ID: 64 lower-case hex digits. */
const REQUEST_ID = /^[0-9a-f]{64}$/;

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
 * its `url` and `headers` getters are not enumerable.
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
 * The request object of `raw`, one request of the need form of the WASM backend:
 * `{ id, method, url, template, origin, headers }`. The object is frozen. Its own
 * enumerable properties are `id`, `method`, `template` and `origin`; `url` and
 * `headers` are not enumerable.
 *
 * Throws `mds::invalid_backend_result` for a value of another shape. The message names
 * the field only, never its value.
 */
export function wasmRequest(raw: unknown): NetRequest {
  if (raw === null || typeof raw !== 'object') throw makeShapeError('request', 'a request must be an object');
  const fields = raw as Readonly<Record<string, unknown>>;
  const id = textField(fields, 'id');
  if (!REQUEST_ID.test(id)) throw makeShapeError('request', '"id" must be 64 lower-case hex digits');
  const method = textField(fields, 'method');
  if (method !== 'GET' && method !== 'HEAD') throw makeShapeError('request', '"method" must be "GET" or "HEAD"');
  const headers = fields['headers'];
  if (!Array.isArray(headers)) throw makeShapeError('request', '"headers" must be an array');

  const request: unknown = Object.create(REQUEST_PROTOTYPE, {
    id: { value: id, enumerable: true },
    method: { value: method, enumerable: true },
    template: { value: textField(fields, 'template'), enumerable: true },
    origin: { value: textField(fields, 'origin'), enumerable: true },
    url: { value: textField(fields, 'url') },
    headers: { value: Object.freeze(headers.map(header)) },
  });
  return Object.freeze(request as NetRequest);
}
