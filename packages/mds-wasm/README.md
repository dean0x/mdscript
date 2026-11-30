# @mdscript/mds-wasm

WebAssembly build of the [MDS (Markdown Script)](https://github.com/dean0x/mdscript)
compiler.

This package is the portable fallback used by [`@mdscript/mds`](https://www.npmjs.com/package/@mdscript/mds)
when the native addon (`@mdscript/mds-napi`) is unavailable, and it powers the
browser build. **Most users should depend on `@mdscript/mds`, not this package
directly**. `@mdscript/mds` selects the native addon on Node and this WASM build
on the web (or as a Node fallback) automatically.

## What's inside

Two builds, selected by package `exports` conditions:

| Condition | Entry | Module type | Init |
|-----------|-------|-------------|------|
| `node` | `dist/node/mds_wasm.js` | CommonJS (`wasm-pack --target nodejs`) | none |
| `browser` / `default` | `dist/web/mds_wasm.js` | ESM (`wasm-pack --target web`) | call `default()` with the `.wasm` URL |

Each build exposes `compile(source, options)`, `check(source, options)`,
`lint(source, options)`, `lintVirtual(modules, entry, options)`, `scanImports(source)`,
`scanImportRecords(source, asBase)` — `scanImports`' paths as `{ path, kind, frontmatterIndex, span }`
records: the directive each is written in (`"extends"`, `"frontmatter"`, `"import"` or
`"export-from"`), a frontmatter import's index in its `imports:` list, and for `@extends` and
`@import` the `span` a `mds::file_not_found` error for the path points at, in the order the resolver
resolves them: the `@extends` base first for a module compiled for itself (`asBase` false), after the
imports for one reached as the base of another template (`asBase` true); the base is recorded on its
own, even when an import names it too. After these records, `scanImportRecords` lists the local data
file of each `data:` entry, as written, with the kind `"data"`, no frontmatter index and no span —
`preflightModule(bytes, display, typed)` — a module file's text from its bytes (a `Uint8Array`),
checked as the native backend checks every file it reads: over 10 MiB is `mds::resource_limit` and
bytes that are not valid UTF-8 are `mds::io`, naming the file by `display` (its path below the project
root); then a file that is neither `.mds` nor a `.md` declaring `type: mds` is `mds::not_mds`, naming
it by `typed` (the path as typed) — and `preflightData(bytes, display)` — a local data file's text
from its bytes, with the same size and UTF-8 checks and no file type check. The bytes are copied
into WebAssembly memory before any check runs, so a caller bounds what it passes: `@mdscript/mds`
reads at most 10 MiB and one byte of a file.

### Options

```js
// compile(source, options)
// options.filename — string (default "input.mds"): key used for this source in the
//   virtual FS and as its name in the generated source map's sources[]. Override when
//   you want a meaningful name to appear in source maps or import paths.
// options.modules — { [key: string]: string }: additional virtual modules for
//   @import resolution. The entry source is inserted under options.filename.
//   A key that ends in exactly .json, .yaml or .yml is a local data file that a data:
//   entry can read. The map holds at most 257 module keys and 10 MiB of module text,
//   and at most 256 data files and 32 MiB of data text: mds::resource_limit otherwise.
// options.moduleAliases — { [key: string]: string }: other keys an import may reach a
//   module by — the key an import resolves to → the key of the module (in modules, or
//   options.filename) it names, which is then the module's name in dependencies,
//   sources[] and a cycle's text. Every alias and module key must be a normalized key
//   (no forbidden characters, no empty/./.. segment, at most 256 segments); every alias
//   must name a module and none may be a module key: mds::invalid_options otherwise,
//   naming the alias (options.moduleAliases["<alias>"]: <reason>). At most 65,536
//   aliases, whose keys and module keys total at most 10 MiB: mds::resource_limit
//   otherwise. Also accepted by check and lint.
// options.vars — { [key: string]: any }: runtime variable overrides.
// options.sourceMap — boolean: generate a Source Map v3 document; result gains .sourceMap.
//   sources[0] is options.filename (default "input.mds"), unless the source @extends
//   a base: then the chain's root base comes first.
// options.sourcesContent — boolean: embed original source text in sourcesContent[]
//   (requires sourceMap: true). ⚠ Privacy: embeds the full template source.
const result = compile(source, { sourceMap: true, vars: { name: 'World' } });
// result.sourceMap is a Source Map v3 object when sourceMap: true

// check(source, options)
// Accepted keys: filename, modules, vars. (sourceMap/sourcesContent are parsed but
// not applied — check does not generate output. Use compile for source maps.)
const checked = check(source, { vars: { name: 'World' } });
// returns { warnings: string[] }

// lint(source, options)
// Accepted keys: filename, modules, vars, rules.
// options.rules — { [ruleName: string]: 'off' | 'info' | 'warn' | 'error' }
//   Unknown rule names emit a warning and lint continues — the unknown name has no effect
//   (the rule is not enforced); unknown severity values throw.
//   When unknown rule names are present, lintResult.lint_warnings is a non-empty string[].
const lintResult = lint(source, { rules: { 'shadow-variable': 'warn' } });
// lintResult: { version: 1, files: [...], truncated: boolean, lint_warnings?: string[] }

// lintVirtual(modules, entry, options)
// modules: { [key: string]: string } — the full virtual module map.
// entry: string — key of the entry module within modules.
// Accepted option keys: vars, rules. (filename and modules are top-level args, not options.)
const vResult = lintVirtual({ 'main.mds': source }, 'main.mds', { rules: {} });
// files[].file key: lint() sets this to options.filename (default "input.mds");
// lintVirtual() sets it to the caller-supplied entry key.
```

### Raw `compileStep` requests

The raw `compileStep` export returns the plain need form when a compile needs a request.
Each request has enumerable fields for the expanded URL and the headers, and a request with a
body has an enumerable `body` field: the body bytes as base64 text.
A text header can contain a runtime value.
A secret header has only a descriptor with its secret name and prefix, not the secret value.
Give the need form to the sender only. Do not log or stringify it.

## Build

```bash
npm run build -w @mdscript/mds-wasm
```

Requires [`wasm-pack`](https://rustwasm.github.io/wasm-pack/) and the
`wasm32-unknown-unknown` Rust target. Output is written to `dist/node` and
`dist/web`.

## License

MIT. See [LICENSE](./LICENSE).
