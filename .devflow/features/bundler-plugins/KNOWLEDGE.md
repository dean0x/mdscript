---
feature: bundler-plugins
name: Bundler Plugins (bundler-utils + Vite/Rollup/Webpack/Rspack)
description: "Use when you change a bundler plugin or loader, the emitted module, watch files, HMR, the build mode or the network option. Keywords: createMdsTransformer, createMdsLoader, BuildMode, NetworkOptions, metadata."
category: component-patterns
directories: ["packages/bundler-utils/", "packages/vite-plugin/", "packages/rollup-plugin/", "packages/webpack-loader/", "packages/rspack-loader/"]
referencedFiles:
  - packages/bundler-utils/src/transform.ts
  - packages/bundler-utils/src/types.ts
  - packages/bundler-utils/src/loader.ts
  - packages/bundler-utils/src/errors.ts
  - packages/bundler-utils/src/project-root.ts
  - packages/bundler-utils/src/frontmatter.ts
  - packages/bundler-utils/src/lazy-init.ts
  - packages/bundler-utils/__test__/net.spec.mjs
  - packages/bundler-utils/__test__/net-harness.mjs
  - packages/bundler-utils/mds.d.ts
  - packages/bundler-utils/src/index.ts
  - packages/vite-plugin/src/index.ts
  - packages/rollup-plugin/src/index.ts
  - packages/webpack-loader/src/index.ts
  - packages/rspack-loader/src/index.ts
created: 2026-06-26
updated: 2026-11-30
---

# Bundler Plugins (bundler-utils + Vite/Rollup/Webpack/Rspack)

## Rules
- **KB-AP-1** Do not use `escapeForJs` for an array or object, or `safeJsonForJs` for a string default export: the emitted module becomes incorrect JS.
- **KB-AP-2** Do not put a literal U+2028 or U+2029 in a regex literal or an object key: the parser reads it as a line end. Use `new RegExp()` and `String.fromCodePoint()`.
- **KB-AP-3** Do not import a type or a value from `@mdscript/mds` into bundler-utils `src/` or `mds.d.ts`: the CJS build and a clean build without the mds dist fail. Copy the shape and keep the copy the same.
- **KB-AP-4** Do not check, copy, merge or default the `network` value in bundler-utils: `compileFileOptions` gives each value other than `undefined` (`null` also) to `compileFile` as given, and `compileFile` checks it.
- **KB-AP-5** Do not put `remoteInputs`, a URL, an origin or a secret name into the `metadata` literal or the watch files: the literal goes into production bundles. The TP-120 tests pin this.
- **KB-AP-6** Do not put an option value into the loader drift warning or into an adapter error: the loader options can hold secret values.
- **KB-AP-7** Loader options are kept from the first call. Later different options (a new grant also) only give a warning, and the first options stay, for the transformer of each build mode also.
- **KB-AP-8** The webpack and rspack loaders lose the line and the column of an error: they give only `formatted.message` to the callback. Vite and Rollup keep the position.
- **KB-AP-9** `formatMdsError` keeps the message, the `help` and the span of an `mds::` error, but not its `code`. Do not expect `mds::network_denied` in the bundler error text.
- **KB-AP-10** `shouldTransform` reads the file for a `.md` id: it peeks at the first `PEEK_BYTES` for `type: mds` frontmatter. Only `.mds` is decided by the extension alone.
- **KB-AP-11** Do not call `mds.init()` on each transform: `LazyInit` calls it once for each transformer or loader instance.
- **KB-AP-12** In a test whose listener is in the test process, do not start the adapter child with a sync spawn: the event loop stops and no listener can answer. Use the async `execFile` of `net.spec.mjs`.
- **KB-AP-13** Do not write a test that asserts only an absence (no connection, no URL, no response value): add a control that finds a planted value and a positive result on the same path.
- **KB-AP-14** Do not use a golden for each adapter or backend as a parity proof: compare the legs with each other, and fail (do not skip) when a backend is missing.
- **KB-AP-15** The Vite and Rollup `_setTransformerForTesting` throw unless `NODE_ENV=test`; the loader one has no gate. Do not add a gate to the loader one.
- **KB-AP-16** The HMR e2e tests run on Linux, or where `MDS_HMR=1` is set (see `hmr-harness.mjs`). They are timing-sensitive.
- **KB-AP-17** Do not read an absent or unknown mode signal as a one-time build: only a proven no-watch build is `'once'`, and each other case is `'repeated'`. A wrong `'once'` sends an effect request again on each rebuild.
- **KB-AP-18** Do not make a new transformer at each `buildStart` or loader call, or share one transformer across build modes: the transformer holds the network session. Keep one transformer for each mode per plugin or loader instance.
- **KB-AP-19** Do not make or check a network session in an adapter: `createMdsTransformer`, the one path of the four adapters, makes it.
- **KB-INV-1** The default export branches on `result.kind` (a string for `markdown`, an array for `messages`). Both kinds emit `metadata` with only the keys `warnings` and `dependencies`.
- **KB-INV-2** `TransformResult.dependencies` are absolute paths (the watch input). `metadata.dependencies` are project-root-relative POSIX paths (no host path in a bundle).
- **KB-INV-3** With no grant (`undefined`, `null`, `{}` or `vars` only), no adapter opens a connection, and a URL data entry with no runtime value fails as network denied. The TP-84 tests pin this.
- **KB-INV-4** All four adapters take `network` in the same `MdsPluginOptions` and send it on one path: `createMdsTransformer` → `compileFileOptions` → `compileFile`.
- **KB-INV-5** An adapter error never holds a response value. A failed URL error names the URL template. The TP-96 tests pin this.
- **KB-INV-6** `NetworkOptions`, `NetworkSecret` and `EffectMethod` in `bundler-utils/src/types.ts` have the same shape as in `packages/mds/src/types.ts`. No test compares them, so change them together.
- **KB-INV-7** A repeated build with a `network` value other than `undefined` or `null` makes one network session at its first transform and gives it to each compile. A one-time build, or no network value, gives no session.
- **KB-INV-8** A repeated build with a `network` value and no `createNetSession` (or no session value) fails before the compile, with a fixed message that holds no option value.

## Overview

`packages/bundler-utils/` is the shared transformation layer of four bundler adapters: `vite-plugin`, `rollup-plugin`, `webpack-loader`, `rspack-loader`. It gives `createMdsTransformer` (used by Vite and Rollup, and inside the loader) and `createMdsLoader` (used by Webpack and Rspack). The emitted JS module branches on the compiled `kind`: a markdown `.mds` emits a string default export, a messages `.mds` emits a `Message[]` default export. The published `mds.d.ts` ambient declaration shows this union type.

The plugin options hold `vars` and `network`. `network` is the network grant of each compile: with it, `compileFile` sends the requests of the URL data entries to the allowed origins. Without it, nothing is sent. bundler-utils only passes the grant on; `@mdscript/mds` checks it.

Each adapter also reads a build mode (`BuildMode`, `'once'` or `'repeated'`) from its bundler. In a repeated build (a dev server, a watch, HMR, or a build with no mode signal), the compiles of one plugin instance share one network session, so `@mdscript/mds` marks them as a repeated build and an effect method also needs the separate grant `allowRepeatedMethods`.

## Core Responsibilities

- `transform.ts`: compile `.mds` files through `MdsApi.compileFile`, emit the JS module source (`export default`), serialize `metadata`, and build the `compileFile` options (`compileFileOptions`)
- `loader.ts`: webpack/rspack integration through `createMdsLoader`
- `errors.ts`: `formatMdsError(err, id)` — makes a `FormattedError` from a thrown value
- `project-root.ts`: a copy of the project-root walk of `@mdscript/mds`, used to absolutize and relativize dependencies
- `frontmatter.ts`: `shouldTransform(id)`, `isMdsExtension(id)`, `cleanId(id)`
- `lazy-init.ts`: `LazyInit<T>` — makes sure that `mds.init()` is awaited one time for each transformer instance
- Build mode: each adapter finds its `BuildMode`; `createMdsTransformer` makes the one network session of a repeated build
- Does NOT: implement compilation, check the network grant or the session value, send requests, manage caching, or do HMR (the Vite wrapper does HMR)

## Standard Structure

### Emitted module contract (post-refactor)

The emitted JS module branches on `result.kind` with an exhaustive `switch` (the `default` case assigns the result to `never` and throws). The `metadata` literal holds the root-relative form of the dependencies, and the `TransformResult` holds the absolute form.

```typescript
// transform.ts — inside transform(), simplified
switch (result.kind) {
  case 'markdown': // a string inside a double-quoted JS literal
    defaultExport = `export default "${escapeForJs(result.output)}";\n`; break;
  case 'messages': // a JSON array literal
    defaultExport = `export default ${safeJsonForJs(result.messages)};\n`; break;
}
const root = findProjectRoot(dirname(id));
const absoluteDeps = result.dependencies.map((dep) => toAbsoluteDependency(root, dep)); // watch input
const metadataDeps = absoluteDeps.map((dep) => toRootRelativePosix(root, dep));        // goes into the bundle
const code = defaultExport +
  `export const metadata = ${safeJsonForJs({ warnings: result.warnings, dependencies: metadataDeps })};\n`;
return { code, dependencies: absoluteDeps, warnings: result.warnings };
```

Takeaways:
- A markdown `.mds` gives `export default "..."`. A messages `.mds` gives `export default [{"role":"...","content":"..."}]`.
- The transformer reads only `kind`, `output` or `messages`, `warnings` and `dependencies`. All other result fields (for example `remoteInputs`) do not go into the module or the `TransformResult`.
- The native backend gives absolute dependencies and the WASM backend gives root-relative ones. The transformer makes both absolute before it returns them.

### safeJsonForJs vs escapeForJs

These two serializers have different contracts and must not be swapped:

- `escapeForJs(str: string): string` — escapes special chars for embedding inside a double-quoted JS string literal (`"..."`)
- `safeJsonForJs(value: unknown): string` — `JSON.stringify` + escapes `<`, U+2028, U+2029 for safe inline `<script>` embedding; used for array/object literals in `export default` and for the `metadata` literal

`escapeForJs` escapes `\`, `"`, `<` (to `<`), `\n`, `\r`, `\0`, U+2028 and U+2029. `safeJsonForJs` escapes `<`, U+2028 and U+2029; `JSON.stringify` does the rest. Both escape `<`, so `</script>` in the content cannot close an enclosing `<script>` block.

`safeJsonForJs` is exported from `transform.ts` so that tests can check the escape behavior directly. `index.ts` does not export it or `escapeForJs`.

### U+2028/U+2029 construction pattern

Literal U+2028 (line separator) and U+2029 (paragraph separator) cannot appear in regex literals or object key literals — the JS parser treats them as line terminators. Always use:

```typescript
// Regex: use new RegExp() string
const JS_ESCAPE_RE = new RegExp('[\\\\\"<\\n\\r\\0\\u2028\\u2029]', 'g');

// Map keys: computed property assignment after the literal
JS_ESCAPE_MAP[String.fromCodePoint(0x2028)] = '\\u2028';
JS_ESCAPE_MAP[String.fromCodePoint(0x2029)] = '\\u2029';
```

### Published type declaration (mds.d.ts)

```typescript
// packages/bundler-utils/mds.d.ts
interface MdsMessage { role: string; content: string; }

declare module '*.mds' {
  // Widened to union: string for markdown, MdsMessage[] for messages
  const content: string | MdsMessage[];
  export default content;
  // dependencies: project-root-relative POSIX paths, never absolute host paths
  export const metadata: { warnings: string[]; dependencies: string[] };
}
```

TypeScript consumers must narrow on `Array.isArray(content)` or similar to distinguish the two variants. The declaration uses a local `MdsMessage` interface (not importing from `@mdscript/mds`) to avoid a dependency cycle.

### MdsApi interface (bundler-utils/src/types.ts)

```typescript
export interface MdsApi {
  compileFile(
    path: string,
    options?: { vars?: Record<string, unknown> | undefined; network?: NetworkOptions | undefined; session?: unknown },
  ): Promise<CompileResult>;
  createNetSession?(): unknown; // optional: an older @mdscript/mds has none
  init(): Promise<void>;
}

export type CompileResult = MarkdownResult | MessagesResult;

export interface MarkdownResult {
  kind: 'markdown'; output: string; warnings: string[]; dependencies: string[];
}
export interface MessagesResult {
  kind: 'messages'; messages: Message[]; warnings: string[]; dependencies: string[];
}
```

The `MdsApi` interface intentionally omits `InitOptions` (bundler plugins always call `init()` with no arguments). `createNetSession` is optional, so an older `@mdscript/mds` still satisfies `MdsApi`: only a repeated build with a network option then fails (KB-INV-8). The loader `isMdsApi` guard accepts a module with no `createNetSession`, and refuses one whose `createNetSession` is not a function (`loader.ts:13-21`).

### createMdsTransformer

```typescript
// Returns: { shouldTransform(id): boolean | Promise<boolean>, transform(id): Promise<TransformResult> }
export function createMdsTransformer(mds: MdsApi, options?: MdsPluginOptions, mode: BuildMode = 'repeated'): { ... }
```

Stateful: `LazyInit<void>` ensures `mds.init()` is awaited once, and the transformer keeps its one network session (see Build Mode and Network Session). `mode` is optional and `'repeated'` when absent; at run time each value other than `'once'` counts as `'repeated'` (the transform test "a mode other than once counts as a repeated build"). The `id` passed to `transform(id)` is trusted (sourced from bundler module pipeline); query/hash stripping is the plugin's responsibility.

## Network Option Flow

### The types

`MdsPluginOptions` has two optional keys: `vars` (runtime template variables) and `network` (`NetworkOptions`). `NetworkOptions`, `NetworkSecret` and `EffectMethod` are copies in `bundler-utils/src/types.ts` of the shapes in `packages/mds/src/types.ts`. `BuildMode` exists only in bundler-utils. `index.ts` exports all four as types:

- `NetworkOptions`: `allow` (the allow items, such as `api.example` or `http://127.0.0.1:8080`), `allowImports` (the opt-in for a URL data entry of an imported module; `false` when absent), `secrets` (host secrets by the name that a template header names), `allowMethods` (the method grant: a list of `EffectMethod`), `repeatedBuild` (the mark of a repeated build; in a repeated build the session sets it, whatever this value is), `allowRepeatedMethods` (the separate grant of the effect methods in a repeated build) and `strictOrigins` (a request with a secret header or an effect method may not reference a value of another origin).
- `NetworkSecret`: `value` (it goes only into a header of a request to `origin`) and `origin` (the allow item of the one origin of the secret).
- `EffectMethod`: each request method other than GET and HEAD (`'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS'`).
- `BuildMode`: `'once' | 'repeated'` (see Build Mode and Network Session).

bundler-utils keeps its own copy for the same reason that `project-root.ts` copies the project-root walk: a static import of the ESM-only `@mdscript/mds` breaks the CJS build (`dist-cjs`), and the `tsconfig.json` of bundler-utils includes only `src/`, so a clean build does not need the mds dist. The limits of the allow list and of the secrets are in the comments of both copies. Do not add a check for them here: `compileFile` checks them.

### From the adapter to compileFile

```typescript
// transform.ts — the one place that builds the compileFile options
function compileFileOptions(options: MdsPluginOptions | undefined, session: unknown): CompileFileOptions | undefined {
  if (options == null) return undefined;
  const { vars, network } = options;
  if (vars === undefined && network === undefined) return undefined; // no options object
  return {
    ...(vars !== undefined ? { vars } : {}),
    ...(network !== undefined ? { network } : {}), // null also goes on, as given
    ...(session !== undefined ? { session } : {}), // only a repeated build with a network value has one
  };
}
```

Takeaways:
- `undefined` is the only value that removes a key. `{ network: null }` goes to `compileFile` as `{ network: null }`, and `compileFile` reads `null` as no grant (the transform test "a network value other than undefined goes to compileFile, which checks it").
- The grant goes on by reference (the transform test "network forwarded to compileFile with vars" asserts the same object). bundler-utils does not copy, freeze, merge or check it.
- With no `vars` and no `network`, `compileFile` gets no options argument (`undefined`).

How each adapter gets the options:

| Adapter | Options source | Transformer |
|---|---|---|
| `vite-plugin`, `rollup-plugin` | `mdsPlugin(options)` | `createMdsTransformer(await import('@mdscript/mds'), options, mode)` at the first `buildStart` of each mode; kept in a `Map<BuildMode, Transformer>` of the plugin instance |
| `webpack-loader`, `rspack-loader` | `this.getOptions()` on the first loader call | `createMdsLoader()` at module scope; `getLazy` keeps one `LazyInit` for each mode, and its factory calls `createMdsTransformer(mod, firstOptions, mode)` |

The loader keeps `JSON.stringify(options)` of the first call in memory to find option drift. When later options differ, it emits a warning that holds no option value, and it keeps the first options for the transformers of all modes (`loader.ts:179-185`). A grant that changes during one build is thus ignored.

### Build Mode and Network Session

Each adapter decides the mode from its bundler, and fails closed: an absent signal is a repeated build.

| Adapter | `'once'` only when | Where |
|---|---|---|
| `vite-plugin` | `configResolved` gave `command === 'build'` and a falsy `build.watch` (the rule by which Vite sets its own watch mode) | `viteMode`, `vite-plugin/src/index.ts:50-52`; kept in `configResolved` (`:169-171`). No `configResolved` call keeps `'repeated'` (`:153`) |
| `rollup-plugin` | `this.meta.watchMode === false` at that `buildStart` | `rollupMode`, `rollup-plugin/src/index.ts:35-37`. No `meta` or no flag is `'repeated'`. Inside a Vite dev server, Vite sets `meta.watchMode` to `true` |
| `webpack-loader`, `rspack-loader` | `this._compiler.watchMode === false` AND `this._compiler.root.watchMode === false` | `loaderMode`, `bundler-utils/src/loader.ts:71-74`. A child compiler (of a plugin) does not copy the watch flag of its parent, so the root compiler decides too. No compiler, root or flag is `'repeated'` |

The webpack and rspack loader packages did not change: the `_compiler` type is in the `LoaderContext` of bundler-utils (`loader.ts:56-60`).

The session rule is in `createMdsTransformer` only (`transform.ts:124-139`), the one path of the four adapters:

```typescript
// transform.ts — inside createMdsTransformer, simplified
const repeated = mode !== 'once';            // fail closed: only a proven one-time build has no session
let session: unknown;                         // one session for the life of the transformer
// in transform(), after init:
if (repeated && options?.network != null) session ??= newSession(mds); // null network: no session
const result = await mds.compileFile(id, compileFileOptions(options, session));
```

Takeaways:
- The session is made at the first transform, not at `createMdsTransformer`, and stays for the life of the transformer. So the life of the transformer is the life of the session record: the adapters keep the transformer across `buildStart` calls and loader calls, and a new plugin or loader instance starts a new record (the "control: a new plugin sends again" tests).
- A `null` network gives no session, because `compileFile` refuses a session with no network option (`packages/mds/src/net/session.ts:45`). The `null` value still goes to `compileFile` as given (KB-AP-4).
- `newSession` (`transform.ts:82-88`) throws `@mdscript/mds gave no network session: check that the installed version is compatible` when `createNetSession` is absent or gives `null`/`undefined`. The throw is before `compileFile`, so no request is sent.
- A one-time build gives no session, and its `network` value (with `repeatedBuild` as the caller set it) goes on unchanged.

### What the grant controls

- No grant (`undefined`, `{}`, `{ vars }` only, or `{ network: null }`): nothing is sent, and a URL data entry with no runtime value fails. The message starts with `network access denied for data entries:` and names the entry (TP-84 in `net.spec.mjs`).
- A value in `vars` with the name of a URL data entry gives that entry its value, and its request is not sent (TP-120 uses this for the entry with the secret header).
- An origin not in `allow`, or a URL data entry of an imported module without `allowImports: true`, is refused before a connection opens. An unknown key in `network` fails with `invalid options: network: unknown option key ...`, and the message lists the seven known keys (TP-99). These texts come from `@mdscript/mds`, not from bundler-utils.
- An effect method (`allowMethods`) in a repeated build with no `allowRepeatedMethods` fails before a connection opens, with a message that ends with `REPEATED_REFUSAL` of the harness (TP-103, TP-137). With the separate grant, an unchanged effect request is sent once over the rebuilds of one plugin instance (TP-136).

### What never leaves the compile

- The `metadata` literal holds only `warnings` and the local file `dependencies`. The `remoteInputs` of a result (URL templates and origins) go into neither the literal nor the watch files (the TP-120 unit test in `transform.spec.mjs` and the TP-120 adapter tests in `net.spec.mjs`).
- The watch files of each adapter hold the local data files of the template (for example a JSON data file), never a URL or a secret name.
- An adapter error names the failed URL template, never a value from a response (TP-96).

## Dependency Patterns

Bundler plugin factories (`vite-plugin`, etc.) import `createMdsTransformer` or `createMdsLoader` from `bundler-utils` and pass in the `@mdscript/mds` module import. The `MdsApi` structural type means the real package satisfies it without an `implements` declaration.

Test mocks for `MdsApi.compileFile` must return the new discriminated-union shape:

```javascript
// Correct mock for transform tests
compileFile: async (id) => ({ kind: 'markdown', output: '# Test', warnings: [], dependencies: [] })
// or
compileFile: async (id) => ({ kind: 'messages', messages: [{role:'user',content:'hi'}], warnings: [], dependencies: [] })
```

Old mocks returning `{ output: ..., warnings: [], deps: [] }` (flat shape) are wrong — update them.

A mock can return more fields than `MarkdownResult` declares (the TP-120 unit test returns `remoteInputs`). The transformer reads only the declared fields, so this is the way to prove that an extra field stays out of the module. Mock tests record the `compileFile` options in `compileFileCalls`, so assert the exact options object there.

## Error Handling

Compilation errors from `mds.compileFile()` (a refused grant and a failed request also) propagate through `transform()` as thrown exceptions. Each adapter catches them, calls `formatMdsError(err, id)`, and reports the result in its own way:

| Adapter | What it reports |
|---|---|
| `vite-plugin` | Throws a new `Error(formatted.message)` with `id` and `loc` (`{ line, column }` when a line is known), for the Vite error overlay |
| `rollup-plugin` | `this.error(formatted.message, pos)` with the position when a line is known |
| `webpack-loader`, `rspack-loader` | `callback(new Error(formatted.message))`: no line, no column, no id field |

`formatMdsError` has three cases:
1. An `Error` with a string `code` that starts with `mds::`: the message, then `\n  help: <help>` when `help` is set, and `line` and `column` from `span` when set. The `code` itself is not copied.
2. Another `Error`: only its message.
3. Any other thrown value: `String(err)`.

`FormattedError` has an optional `frame` field, but `formatMdsError` never sets it. Every adapter error holds the `@mdscript/mds` message unchanged; bundler-utils adds no option value to it.

## Anti-Patterns

### KB-AP-1 — escapeForJs and safeJsonForJs swapped
`escapeForJs` is only correct for a string value inside `"..."`. `safeJsonForJs` adds no string quotes, so a string default export made with it is not a string literal. Use `safeJsonForJs` for `export default [{...}]` and for `metadata`.

### KB-AP-2 — literal U+2028/U+2029 in source
The JS parser treats them as line terminators in a regex literal or a map key. Use `new RegExp()` and `String.fromCodePoint()`, as in the U+2028/U+2029 construction pattern above.

### KB-AP-3 — importing from @mdscript/mds
`mds.d.ts` uses the local `MdsMessage` to prevent a dependency cycle. `src/` copies `NetworkOptions`, `NetworkSecret`, `EffectMethod` and the project-root walk, because a static import of the ESM-only package breaks `dist-cjs` with `ERR_REQUIRE_ESM`. The loader gets the real module only at run time, through the `new Function('return import("@mdscript/mds")')` shim. When the shape in `packages/mds/src/types.ts` changes, change the copy (KB-INV-6).

### KB-AP-4 — handling the grant in bundler-utils
`compileFile` checks the grant and refuses an unknown key or a bad value. A check, a default or a copy in bundler-utils gives a second rule that can differ from the real one. A filter (for example one that removes `null`) also changes what `compileFile` sees: the transform test for `{ network: null }` pins that `null` goes on as given.

### KB-AP-5 — remote inputs in the bundle
The `metadata` literal lands in production bundles, and the watch files go to the bundler. Neither may carry a URL template, an expanded URL, an origin or a secret name. Keep `metadata` to `warnings` and the root-relative `dependencies`; the TP-120 unit test asserts its exact key list.

### KB-AP-6 — option values in a warning or an error
The loader keeps the serialized first options (secret values also) only in memory. Its drift warning and the adapter errors hold no option value. Keep it so when you change a message.

### KB-AP-11 — calling init on each transform
`LazyInit` calls `mds.init()` one time. A call on each transform is wasteful and can break the WASM backend.

### KB-AP-12, KB-AP-13, KB-AP-14 — network adapter tests
`net.spec.mjs` runs the four adapters on real `@mdscript/mds` in one child process for each backend, because the backend is chosen once in each process. The HTTP listeners (`listen` of the shared `__test__/net-harness.mjs`) bind `127.0.0.1:0` in the test process, so the child must run asynchronously (`execFile`). A `spawnSync` blocks the event loop of the test process, and then no listener can answer. The build mode tests (TP-103, TP-136, TP-137 in `net.spec.mjs`, and the build mode tests of `loader.spec.mjs`, the Vite `plugin.spec.mjs` and the Rollup `watch.spec.mjs`) run the real bundlers in the test process and import the harness by relative path: `listen` (with `posts()`, the count of POST requests), `project`, `postEntry`, `postNetwork`, `exportOf` and `REPEATED_REFUSAL` (the message end of an effect method in a repeated build with no separate grant).

Each absence check (no connection, no URL in `metadata`, no response value in an error) comes with a control: the same check finds a planted value, and a positive result (a sent request, a listed data file, the URL template in the message) shows that the path was reached. An absence check alone passes for any output.

A leg that runs on the wrong backend fails (`runAdapters` asserts `getBackend()`). `net.spec.mjs` compares each adapter with a fixed expected value. For a parity claim across the backends, use a test that compares the two legs with each other, as `backend-parity.spec.mjs` and `data-deps.spec.mjs` do. A golden for each leg cannot find a difference between the legs, and a skipped leg compares nothing.

### KB-AP-17 — an absent mode signal read as a one-time build
A one-time build has no session, so `@mdscript/mds` does not mark its compiles as a repeated build, and an effect method needs only `allowMethods`. If a dev server or a watch is read as `'once'`, each rebuild sends the effect request again. Each mode function thus gives `'once'` only on a positive signal (a strict `=== false`, or Vite `command === 'build'` with no `build.watch`), and `createMdsTransformer` reads each mode other than `'once'` as `'repeated'`. The loader reads the root compiler too, because a child compiler of a watch shows `watchMode: false`. The build mode tests of each adapter refuse a POST for each absent signal, with a no-watch build that sends one POST as the control.

### KB-AP-18 — transformer lifetime
Before the build mode, Vite and Rollup made a new transformer at each `buildStart`. A watch runs `buildStart` for each rebuild, so each rebuild got a new session and an empty record of the effect requests. Now each plugin keeps a `Map<BuildMode, Transformer>` across `buildStart` calls (no `await` between the read and the write, so concurrent calls share one), and each loader keeps one `LazyInit` for each mode. One transformer for all modes is also wrong: a watch after a one-time build in the same process would use the transformer with no session (the tests "a one-time build and then a watch of one plugin" and "a one-time call and then a watch call of one loader").

### KB-AP-19 — the session in one place
A limit or a check that only one path applies can be passed by a parallel path. So the four adapters only find the mode and give it to `createMdsTransformer`; the session rule, the null-network rule and the `newSession` failure are in that one function. An adapter that makes its own session, or checks the session value, gives a second rule that can differ.

### Emitting `export default null` or `export default undefined` for messages
The inactive case must be omitted at the napi level; the transformer always has a real messages array.

## Gotchas

### KB-AP-7 — loader options from the first call
`createMdsLoader` makes one transformer from the first `getOptions()` result. The webpack and rspack loader packages call `createMdsLoader()` at module scope, so the first options are kept for the process. Different options later give the warning `mds-loader: options changed between invocations ...`, and the first options stay. Use a separate bundler process for a different grant. Tests call `_resetForTesting()` before each run, as `net.spec.mjs` does.

### KB-AP-8, KB-AP-9 — error detail by adapter
See Error Handling. The loader error has only the message text. No adapter error text holds the `mds::` code, so match on the message text (as `net.spec.mjs` does), not on the code.

### KB-AP-10 — shouldTransform for .md files
For a `.md` id, `shouldTransform` opens the file, reads the first `PEEK_BYTES`, and looks for a closed `---` block with a `type: mds` key. It returns a Promise in this case and a boolean for `.mds` or for another extension. A read error gives `false`. The doc comment says 500 bytes, but `PEEK_BYTES` is the value used.

### KB-AP-15 — test hooks
The Vite and Rollup `_setTransformerForTesting` throw unless `NODE_ENV=test`. The loader `_setTransformerForTesting` has no gate, to match the original webpack-loader behavior; the comment in `loader.ts` says not to add one. An injected transformer serves every build mode: Vite and Rollup `buildStart` use it whatever the mode is, and the loader returns it before its map of modes. A test of the mode thus needs the real `@mdscript/mds`, not an injected transformer.

### KB-INV-7, KB-INV-8 — session gotchas
- The session is made at the first transform with a network value, not when the transformer is made. A transformer that never transforms makes no session.
- With no `network` value (`undefined` or `null`), a repeated build compiles as before, also on an older `@mdscript/mds` with no `createNetSession`. Only the network grant needs the session.
- The `newSession` message holds no option value (KB-AP-6). It says to check the installed version, because the usual cause is an older `@mdscript/mds`.

### KB-AP-16 — HMR e2e tests
`hmr-harness.mjs` turns them on for Linux (inotify) or when `MDS_HMR=1` is set. They are timing-sensitive and can fail on a re-run.

### Other behaviors
- `metadata` is emitted as a named export on BOTH kinds. Consumers that only use `metadata.dependencies` do not need to branch on kind.
- Watch mode: `addWatchFile` / `addDependency` are called with the absolute `result.dependencies`, for each kind. The Vite plugin also adds each canonical dependency to its `transformed` set, and `handleHotUpdate` sends a full reload for a tracked file.
- `LazyInit` stores state for each instance. Each call to `createMdsTransformer` or `createMdsLoader` makes an independent lazy initializer. A loader keeps one transformer `LazyInit` for each build mode; `_resetForTesting` clears all of them.
- A loader factory that rejects keeps its captured options, and the next call tries the factory again: `LazyInit` has no attempt limit.

## Key Files

- `packages/bundler-utils/src/transform.ts` — `createMdsTransformer` (with the build mode and the session), `newSession`, `compileFileOptions`, `safeJsonForJs`, `escapeForJs`, kind-branching emit logic
- `packages/bundler-utils/src/types.ts` — `MdsApi` (optional `createNetSession`), `BuildMode`, `CompileResult`, `MarkdownResult`, `MessagesResult`, `Message`, `TransformResult`, `MdsPluginOptions`, `NetworkOptions`, `NetworkSecret`, `EffectMethod`, `FormattedError`
- `packages/bundler-utils/src/errors.ts` — `formatMdsError`
- `packages/bundler-utils/src/project-root.ts` — copied project-root walk; absolute and root-relative dependency forms
- `packages/bundler-utils/mds.d.ts` — ambient `*.mds` module declaration; `string | MdsMessage[]` default export type
- `packages/bundler-utils/src/loader.ts` — `createMdsLoader` (Webpack/Rspack variant), `loaderMode`, the `_compiler` type, the CJS dynamic-import shim, the option drift warning
- `packages/bundler-utils/src/index.ts` — the public exports, the `NetworkOptions`, `NetworkSecret`, `EffectMethod` and `BuildMode` types also
- `packages/vite-plugin/src/index.ts`, `packages/rollup-plugin/src/index.ts` — plugin wrappers; options from the factory argument; `viteMode` and `rollupMode`; one transformer for each mode
- `packages/webpack-loader/src/index.ts`, `packages/rspack-loader/src/index.ts` — one `createMdsLoader()` at module scope
- `packages/bundler-utils/__test__/net.spec.mjs` — the network tests of the four adapters on both backends (TP-84, TP-96, TP-99, TP-120) and the real-bundler build mode tests (TP-103, TP-136, TP-137)
- `packages/bundler-utils/__test__/net-harness.mjs` — the shared listener, project, POST template and grant helpers of the network and build mode tests
- `packages/bundler-utils/__test__/transform.spec.mjs` — mock tests of the `compileFile` options and of the metadata contract

## Related

- Feature: mds-js — the `@mdscript/mds` package that implements `MdsApi`; `CompileResult` union defined in `packages/mds/src/types.ts` mirrors the `MdsApi.compileFile` return type. It also defines the source `NetworkOptions`, `NetworkSecret` and `EffectMethod` shapes and `createNetSession`, and checks the grant and the session
- Feature: mds-napi — the native backend that produces the discriminated-union result consumed via `MdsApi`
- Feature: mds-compiler — `CompiledOutput::Messages(Vec<Message>)` is the Rust type that drives messages mode; its wire format shapes the JS `MessagesResult`
