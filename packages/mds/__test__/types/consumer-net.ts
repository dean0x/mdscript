/**
 * Type checks for the network option, the step API types and the request objects, on
 * both entries (one option type set for both entries).
 *
 * Each `@ts-expect-error` is a negative case: if the type accepts the code below it,
 * tsc reports "Unused '@ts-expect-error' directive" and the run fails. The code below
 * each one must cause a type error with and without exact optional property types.
 */
import type {
  CheckOptions,
  CompileAsyncOptions,
  CompileFileOptions,
  CompileOptions,
  CompileStepOptions,
  EffectMethod,
  FetchStateJson,
  LintOptions,
  NetRequest,
  NetRequestTemplate,
  NetSession,
  NetworkOptions,
  RemoteInput,
  StepNetworkOptions,
  StepResult,
  TransportFailureKind,
} from '../../dist/node.js';
import type * as browser from '../../dist/browser.js';

// ── The network option ────────────────────────────────────────────────────────

const _network: NetworkOptions = {
  allow: ['api.example', 'http://127.0.0.1:8080'],
  allowImports: true,
  secrets: { TOKEN: { value: 'v', origin: 'api.example' } },
};
const _stepNetwork: StepNetworkOptions = { ..._network, runKey: '0'.repeat(64) };
const _fileNetwork: CompileFileOptions = { vars: {}, network: _network };
const _asyncNetwork: CompileAsyncOptions = { basePath: '/dir', sourceMap: true, network: _network };
const _asyncNoNetwork: CompileAsyncOptions = { vars: {} };
const _stepOptions: CompileStepOptions = { basePath: '/dir', network: _stepNetwork };

// The browser entry names the same types.
const _browserNetwork: browser.NetworkOptions = _network;
const _browserStep: browser.CompileStepOptions = _stepOptions;

// @ts-expect-error — the allow list is required
const _noAllow: NetworkOptions = {};
// @ts-expect-error — a secret needs its origin
const _secretNoOrigin: NetworkOptions = { allow: [], secrets: { TOKEN: { value: 'v' } } };
// @ts-expect-error — a step network option needs the run key
const _stepNoKey: CompileStepOptions = { network: _network };
// @ts-expect-error — a step needs the network option
const _stepNoNetwork: CompileStepOptions = {};
// @ts-expect-error — compile takes no network option
const _compileNetwork: CompileOptions = { network: _network };
// @ts-expect-error — check takes no network option
const _checkNetwork: CheckOptions = { network: _network };
// @ts-expect-error — lint takes no network option
const _lintNetwork: LintOptions = { network: _network };

// The method grant, the repeated-build keys and the strict origin option.
const _effectMethod: EffectMethod = 'OPTIONS';
const _effectNetwork: NetworkOptions = {
  allow: [],
  allowMethods: ['POST', 'PUT', 'PATCH', 'DELETE', _effectMethod],
  repeatedBuild: true,
  allowRepeatedMethods: true,
  strictOrigins: true,
};
// @ts-expect-error — GET needs no method grant
const _getGrant: NetworkOptions = { allow: [], allowMethods: ['GET'] };
// @ts-expect-error — a method name is in upper case
const _lowerGrant: NetworkOptions = { allow: [], allowMethods: ['post'] };
void _effectMethod; void _effectNetwork; void _getGrant; void _lowerGrant;

// ── The fetch state ───────────────────────────────────────────────────────────

const _failure: TransportFailureKind = 'address-refused';
const _methodRefused: TransportFailureKind = 'method-refused';
void _methodRefused;
const _state: FetchStateJson = {
  responses: {
    ['a'.repeat(64)]: { status: 200, headers: [['content-type', 'application/json']], body: 'e30=' },
    ['b'.repeat(64)]: { failed: _failure },
  },
};
// @ts-expect-error — not a failure kind
const _badFailure: FetchStateJson = { responses: { x: { failed: 'refused' } } };
// @ts-expect-error — the body of an HTTP answer is base64 text
const _badBody: FetchStateJson = { responses: { x: { status: 200, headers: [], body: new Uint8Array(0) } } };

// ── Step results and requests ─────────────────────────────────────────────────

declare const _step: StepResult;
if (_step.kind === 'need') {
  const requests: readonly NetRequest[] = _step.requests;
  const left: number = _step.bodyBytesLeft;
  const first = requests[0];
  if (first !== undefined) {
    const template: NetRequestTemplate = first.toJSON();
    const url: string = first.url;
    for (const header of first.headers) {
      const name: string = header.name;
      if ('secret' in header) {
        const prefix: string = header.prefix;
        void prefix;
      }
      void name;
    }
    // @ts-expect-error — a request is read only
    first.url = 'https://other.example/';
    // The body is the bytes to send, or null for a request with no body.
    const body: Uint8Array | null = first.body;
    const method: 'GET' | 'HEAD' | EffectMethod = first.method;
    // @ts-expect-error — the body is not text
    const bodyText: string = first.body;
    void template; void url; void body; void method; void bodyText;
  }
  void left;
  // @ts-expect-error — a need step has no result
  void _step.result;
} else {
  const result = _step.result;
  const inputs: RemoteInput[] | undefined = result.remoteInputs;
  void inputs;
}

void _network; void _stepNetwork; void _fileNetwork; void _asyncNetwork; void _asyncNoNetwork;
void _stepOptions; void _browserNetwork; void _browserStep;
void _noAllow; void _secretNoOrigin; void _stepNoKey; void _stepNoNetwork;
void _compileNetwork; void _checkNetwork; void _lintNetwork;
void _state; void _badFailure; void _badBody;

// ── The public functions of both entries ──────────────────────────────────────

declare const nodeApi: typeof import('../../dist/node.js');
declare const browserApi: typeof import('../../dist/browser.js');

const _nodeAsync: Promise<import('../../dist/node.js').CompileResult> = nodeApi.compileAsync('', { network: _network });
const _nodeAsyncPlain: Promise<import('../../dist/node.js').CompileResult> = nodeApi.compileAsync('');
const _nodeFile: Promise<import('../../dist/node.js').CompileResult> = nodeApi.compileFile('a.mds', { network: _network });
const _nodeStart: StepResult = nodeApi.compileStep('', _stepOptions);
const _nodeResume: StepResult = nodeApi.compileStep('', _stepOptions, _state);
const _browserAsync: Promise<browser.CompileResult> = browserApi.compileAsync('', { network: _network });
const _browserStepResult: browser.StepResult = browserApi.compileStep('', _stepOptions, _state);

// @ts-expect-error — compileStep needs its options
void nodeApi.compileStep('');
// @ts-expect-error — the step network option needs the run key
void browserApi.compileStep('', { network: _network });
// @ts-expect-error — compile takes no network option
void nodeApi.compile('', { network: _network });
// @ts-expect-error — the browser compile takes no network option
void browserApi.compile('', { network: _network });

void _nodeAsync; void _nodeAsyncPlain; void _nodeFile; void _nodeStart; void _nodeResume;
void _browserAsync; void _browserStepResult;

// ── The network session ───────────────────────────────────────────────────────

const _session: NetSession = nodeApi.createNetSession();
const _browserSession: browser.NetSession = browserApi.createNetSession();
const _fileSession: CompileFileOptions = { network: _network, session: _session };
const _asyncSession: CompileAsyncOptions = { network: _network, session: _browserSession };
// @ts-expect-error — a session is a value of createNetSession()
const _fakeSession: CompileAsyncOptions = { network: _network, session: {} };
// @ts-expect-error — a step takes no session
const _stepSession: CompileStepOptions = { network: _stepNetwork, session: _session };
// @ts-expect-error — compile takes no session
const _compileSession: CompileOptions = { session: _session };

void _session; void _browserSession; void _fileSession; void _asyncSession;
void _fakeSession; void _stepSession; void _compileSession;
