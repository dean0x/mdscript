---
feature: bundler-plugins
name: Bundler Plugins (bundler-utils + Vite/Rollup/Webpack/Rspack)
description: "Use when you change a bundler plugin or loader, the emitted module, watch files, HMR or the network option. Keywords: bundler-utils, createMdsTransformer, createMdsLoader, NetworkOptions, metadata."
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
  - packages/bundler-utils/mds.d.ts
  - packages/bundler-utils/src/index.ts
  - packages/vite-plugin/src/index.ts
  - packages/rollup-plugin/src/index.ts
  - packages/webpack-loader/src/index.ts
  - packages/rspack-loader/src/index.ts
created: 2026-06-26
updated: 2026-11-29
---

# Bundler Plugins (bundler-utils + Vite/Rollup/Webpack/Rspack)

## Rules
- **KB-AP-1** Do not use `escapeForJs` for an array or object, or `safeJsonForJs` for a string default export: the emitted module becomes incorrect JS.
- **KB-AP-2** Do not put a literal U+2028 or U+2029 in a regex literal or an object key: the parser reads it as a line end. Use `new RegExp()` and `String.fromCodePoint()`.
- **KB-AP-3** Do not import a type or a value from `@mdscript/mds` into bundler-utils `src/` or `mds.d.ts`: the CJS build and a clean build without the mds dist fail. Copy the shape and keep the copy the same.
- **KB-AP-4** Do not check, copy, merge or default the `network` value in bundler-utils: `compileFileOptions` gives each value other than `undefined` (`null` also) to `compileFile` as given, and `compileFile` checks it.
- **KB-AP-5** Do not put `remoteInputs`, a URL, an origin or a secret name into the `metadata` literal or the watch files: the literal goes into production bundles. The TP-120 tests pin this.
- **KB-AP-6** Do not put an option value into the loader drift warning or into an adapter error: the loader options can hold secret values.
- **KB-AP-7** Loader options are kept from the first call. Later different options (a new grant also) only give a warning, and the first options stay.
- **KB-AP-8** The webpack and rspack loaders lose the line and the column of an error: they give only `formatted.message` to the callback. Vite and Rollup keep the position.
- **KB-AP-9** `formatMdsError` keeps the message, the `help` and the span of an `mds::` error, but not its `code`. Do not expect `mds::network_denied` in the bundler error text.
- **KB-AP-10** `shouldTransform` reads the file for a `.md` id: it peeks at the first `PEEK_BYTES` for `type: mds` frontmatter. Only `.mds` is decided by the extension alone.
- **KB-AP-11** Do not call `mds.init()` on each transform: `LazyInit` calls it once for each transformer or loader instance.
- **KB-AP-12** In a test whose listener is in the test process, do not start the adapter child with a sync spawn: the event loop stops and no listener can answer. Use the async `execFile` of `net.spec.mjs`.
- **KB-AP-13** Do not write a test that asserts only an absence (no connection, no URL, no response value): add a control that finds a planted value and a positive result on the same path.
- **KB-AP-14** Do not use a golden for each adapter or backend as a parity proof: compare the legs with each other, and fail (do not skip) when a backend is missing.
- **KB-AP-15** The Vite and Rollup `_setTransformerForTesting` throw unless `NODE_ENV=test`; the loader one has no gate. Do not add a gate to the loader one.
- **KB-AP-16** The HMR e2e tests run on Linux, or where `MDS_HMR=1` is set (see `hmr-harness.mjs`). They are timing-sensitive.
- **KB-INV-1** The default export branches on `result.kind` (a string for `markdown`, an array for `messages`). Both kinds emit `metadata` with only the keys `warnings` and `dependencies`.
- **KB-INV-2** `TransformResult.dependencies` are absolute paths (the watch input). `metadata.dependencies` are project-root-relative POSIX paths (no host path in a bundle).
- **KB-INV-3** With no grant (`undefined`, `null`, `{}` or `vars` only), no adapter opens a connection, and a URL data entry with no runtime value fails as network denied. The TP-84 tests pin this.
- **KB-INV-4** All four adapters take `network` in the same `MdsPluginOptions` and send it on one path: `createMdsTransformer` → `compileFileOptions` → `compileFile`.
- **KB-INV-5** An adapter error never holds a response value. A failed URL error names the URL template. The TP-96 tests pin this.
- **KB-INV-6** `NetworkOptions` and `NetworkSecret` in `bundler-utils/src/types.ts` have the same shape as in `packages/mds/src/types.ts`. No test compares the two, so change them together.

## Overview

`packages/bundler-utils/` is the shared transformation layer of four bundler adapters: `vite-plugin`, `rollup-plugin`, `webpack-loader`, `rspack-loader`. It gives `createMdsTransformer` (used by Vite and Rollup, and inside the loader) and `createMdsLoader` (used by Webpack and Rspack). The emitted JS module branches on the compiled `kind`: a markdown `.mds` emits a string default export, a messages `.mds` emits a `Message[]` default export. The published `mds.d.ts` ambient declaration shows this union type.

The plugin options hold `vars` and `network`. `network` is the network grant of each compile: with it, `compileFile` sends the requests of the URL data entries to the allowed origins. Without it, nothing is sent. bundler-utils only passes the grant on; `@mdscript/mds` checks it.

## Core Responsibilities

- `transform.ts`: compile `.mds` files through `MdsApi.compileFile`, emit the JS module source (`export default`), serialize `metadata`, and build the `compileFile` options (`compileFileOptions`)
- `loader.ts`: webpack/rspack integration through `createMdsLoader`
- `errors.ts`: `formatMdsError(err, id)` — makes a `FormattedError` from a thrown value
- `project-root.ts`: a copy of the project-root walk of `@mdscript/mds`, used to absolutize and relativize dependencies
- `frontmatter.ts`: `shouldTransform(id)`, `isMdsExtension(id)`, `cleanId(id)`
- `lazy-init.ts`: `LazyInit<T>` — makes sure that `mds.init()` is awaited one time for each transformer instance
- Does NOT: implement compilation, check the network grant, send requests, manage caching, or do HMR (the Vite wrapper does HMR)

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
    options?: { vars?: Record<string, unknown> | undefined; network?: NetworkOptions | undefined },
  ): Promise<CompileResult>;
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

The `MdsApi` interface intentionally omits `InitOptions` (bundler plugins always call `init()` with no arguments).

### createMdsTransformer

```typescript
// Returns: { shouldTransform(id): boolean, transform(id): Promise<TransformResult> }
export function createMdsTransformer(mds: MdsApi, options?: MdsPluginOptions): { ... }
```

Stateful: `LazyInit<void>` ensures `mds.init()` is awaited once. The `id` passed to `transform(id)` is trusted (sourced from bundler module pipeline); query/hash stripping is the plugin's responsibility.

## Network Option Flow

### The types

`MdsPluginOptions` has two optional keys: `vars` (runtime template variables) and `network` (`NetworkOptions`). `NetworkOptions` and `NetworkSecret` are copies in `bundler-utils/src/types.ts` of the shapes in `packages/mds/src/types.ts`, and `index.ts` exports both as types:

- `NetworkOptions`: `allow` (the allow items, such as `api.example` or `http://127.0.0.1:8080`), `allowImports` (the opt-in for a URL data entry of an imported module; `false` when absent) and `secrets` (host secrets by the name that a template header names).
- `NetworkSecret`: `value` (it goes only into a header of a request to `origin`) and `origin` (the allow item of the one origin of the secret).

bundler-utils keeps its own copy for the same reason that `project-root.ts` copies the project-root walk: a static import of the ESM-only `@mdscript/mds` breaks the CJS build (`dist-cjs`), and the `tsconfig.json` of bundler-utils includes only `src/`, so a clean build does not need the mds dist. The limits of the allow list and of the secrets are in the comments of both copies. Do not add a check for them here: `compileFile` checks them.

### From the adapter to compileFile

```typescript
// transform.ts — the one place that builds the compileFile options
function compileFileOptions(options: MdsPluginOptions | undefined): CompileFileOptions | undefined {
  if (options == null) return undefined;
  const { vars, network } = options;
  if (vars === undefined && network === undefined) return undefined; // no options object
  return {
    ...(vars !== undefined ? { vars } : {}),
    ...(network !== undefined ? { network } : {}), // null also goes on, as given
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
| `vite-plugin`, `rollup-plugin` | `mdsPlugin(options)` | `createMdsTransformer(await import('@mdscript/mds'), options)` in `buildStart` |
| `webpack-loader`, `rspack-loader` | `this.getOptions()` on the first loader call | `createMdsLoader()` at module scope; the lazy factory calls `createMdsTransformer(mod, options)` |

The loader keeps `JSON.stringify(options)` of the first call in memory to find option drift. When later options differ, it emits a warning that holds no option value, and it keeps the first transformer. A grant that changes during one build is thus ignored.

### What the grant controls

- No grant (`undefined`, `{}`, `{ vars }` only, or `{ network: null }`): nothing is sent, and a URL data entry with no runtime value fails. The message starts with `network access denied for data entries:` and names the entry (TP-84 in `net.spec.mjs`).
- A value in `vars` with the name of a URL data entry gives that entry its value, and its request is not sent (TP-120 uses this for the entry with the secret header).
- An origin not in `allow`, or a URL data entry of an imported module without `allowImports: true`, is refused before a connection opens. An unknown key in `network` fails with `invalid options: network: unknown option key ...` (TP-99). These texts come from `@mdscript/mds`, not from bundler-utils.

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
`mds.d.ts` uses the local `MdsMessage` to prevent a dependency cycle. `src/` copies `NetworkOptions`, `NetworkSecret` and the project-root walk, because a static import of the ESM-only package breaks `dist-cjs` with `ERR_REQUIRE_ESM`. The loader gets the real module only at run time, through the `new Function('return import("@mdscript/mds")')` shim. When the shape in `packages/mds/src/types.ts` changes, change the copy (KB-INV-6).

### KB-AP-4 — handling the grant in bundler-utils
`compileFile` checks the grant and refuses an unknown key or a bad value. A check, a default or a copy in bundler-utils gives a second rule that can differ from the real one. A filter (for example one that removes `null`) also changes what `compileFile` sees: the transform test for `{ network: null }` pins that `null` goes on as given.

### KB-AP-5 — remote inputs in the bundle
The `metadata` literal lands in production bundles, and the watch files go to the bundler. Neither may carry a URL template, an expanded URL, an origin or a secret name. Keep `metadata` to `warnings` and the root-relative `dependencies`; the TP-120 unit test asserts its exact key list.

### KB-AP-6 — option values in a warning or an error
The loader keeps the serialized first options (secret values also) only in memory. Its drift warning and the adapter errors hold no option value. Keep it so when you change a message.

### KB-AP-11 — calling init on each transform
`LazyInit` calls `mds.init()` one time. A call on each transform is wasteful and can break the WASM backend.

### KB-AP-12, KB-AP-13, KB-AP-14 — network adapter tests
`net.spec.mjs` runs the four adapters on real `@mdscript/mds` in one child process for each backend, because the backend is chosen once in each process. Its HTTP listeners bind `127.0.0.1:0` in the test process, so the child must run asynchronously (`execFile`). A `spawnSync` blocks the event loop of the test process, and then no listener can answer.

Each absence check (no connection, no URL in `metadata`, no response value in an error) comes with a control: the same check finds a planted value, and a positive result (a sent request, a listed data file, the URL template in the message) shows that the path was reached. An absence check alone passes for any output.

A leg that runs on the wrong backend fails (`runAdapters` asserts `getBackend()`). `net.spec.mjs` compares each adapter with a fixed expected value. For a parity claim across the backends, use a test that compares the two legs with each other, as `backend-parity.spec.mjs` and `data-deps.spec.mjs` do. A golden for each leg cannot find a difference between the legs, and a skipped leg compares nothing.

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
The Vite and Rollup `_setTransformerForTesting` throw unless `NODE_ENV=test`. The loader `_setTransformerForTesting` has no gate, to match the original webpack-loader behavior; the comment in `loader.ts` says not to add one.

### KB-AP-16 — HMR e2e tests
`hmr-harness.mjs` turns them on for Linux (inotify) or when `MDS_HMR=1` is set. They are timing-sensitive and can fail on a re-run.

### Other behaviors
- `metadata` is emitted as a named export on BOTH kinds. Consumers that only use `metadata.dependencies` do not need to branch on kind.
- Watch mode: `addWatchFile` / `addDependency` are called with the absolute `result.dependencies`, for each kind. The Vite plugin also adds each canonical dependency to its `transformed` set, and `handleHotUpdate` sends a full reload for a tracked file.
- `LazyInit` stores state for each instance. Each call to `createMdsTransformer` or `createMdsLoader` makes an independent lazy initializer.
- A loader factory that rejects keeps its captured options, and the next call tries the factory again: `LazyInit` has no attempt limit.

## Key Files

- `packages/bundler-utils/src/transform.ts` — `createMdsTransformer`, `compileFileOptions`, `safeJsonForJs`, `escapeForJs`, kind-branching emit logic
- `packages/bundler-utils/src/types.ts` — `MdsApi`, `CompileResult`, `MarkdownResult`, `MessagesResult`, `Message`, `TransformResult`, `MdsPluginOptions`, `NetworkOptions`, `NetworkSecret`, `FormattedError`
- `packages/bundler-utils/src/errors.ts` — `formatMdsError`
- `packages/bundler-utils/src/project-root.ts` — copied project-root walk; absolute and root-relative dependency forms
- `packages/bundler-utils/mds.d.ts` — ambient `*.mds` module declaration; `string | MdsMessage[]` default export type
- `packages/bundler-utils/src/loader.ts` — `createMdsLoader` (Webpack/Rspack variant), the CJS dynamic-import shim, the option drift warning
- `packages/bundler-utils/src/index.ts` — the public exports, the `NetworkOptions` and `NetworkSecret` types also
- `packages/vite-plugin/src/index.ts`, `packages/rollup-plugin/src/index.ts` — plugin wrappers; options from the factory argument
- `packages/webpack-loader/src/index.ts`, `packages/rspack-loader/src/index.ts` — one `createMdsLoader()` at module scope
- `packages/bundler-utils/__test__/net.spec.mjs` — the network tests of the four adapters on both backends (TP-84, TP-96, TP-99, TP-120)
- `packages/bundler-utils/__test__/transform.spec.mjs` — mock tests of the `compileFile` options and of the metadata contract

## Related

- Feature: mds-js — the `@mdscript/mds` package that implements `MdsApi`; `CompileResult` union defined in `packages/mds/src/types.ts` mirrors the `MdsApi.compileFile` return type. It also defines the source `NetworkOptions` and `NetworkSecret` shapes and checks the grant
- Feature: mds-napi — the native backend that produces the discriminated-union result consumed via `MdsApi`
- Feature: mds-compiler — `CompiledOutput::Messages(Vec<Message>)` is the Rust type that drives messages mode; its wire format shapes the JS `MessagesResult`
