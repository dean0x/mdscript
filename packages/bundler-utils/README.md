# @mdscript/bundler-utils

Shared transform utilities for MDS bundler plugins (Vite, Rollup, Webpack).

## Installation

```sh
npm install @mdscript/bundler-utils
```

## Peer dependencies

```sh
npm install @mdscript/mds
```

## Usage

This package is primarily consumed by the bundler-specific plugin packages
(`@mdscript/vite-plugin`, `@mdscript/rollup-plugin`, `@mdscript/webpack-loader`). You only
need to use it directly if you are writing a plugin for another bundler.

```ts
import { createMdsTransformer, formatMdsError, shouldTransform } from '@mdscript/bundler-utils';

// Lazily initialize (call once per build, after loading @mdscript/mds).
// The third argument is the build mode: 'once' for a proven one-time build, else 'repeated'.
const mds = await import('@mdscript/mds');
const transformer = createMdsTransformer(mds, { vars: { env: 'production' } }, 'once');

// Transform a .mds file to a JavaScript module
if (await transformer.shouldTransform('/path/to/file.mds')) {
  const result = await transformer.transform('/path/to/file.mds');
  // result.code        - JS module source
  // result.dependencies - ABSOLUTE paths of transitively imported files (functional watch input)
  // result.warnings    - non-fatal compiler warnings
}
```

## TypeScript module declarations

To tell TypeScript about `.mds` imports, add the following to your `tsconfig.json`:

```json
{
  "compilerOptions": {
    "types": ["@mdscript/bundler-utils/mds"]
  }
}
```

Or add a triple-slash reference in any `.d.ts` file in your project:

```ts
/// <reference types="@mdscript/bundler-utils/mds" />
```

This makes `import content from './prompt.mds'` type-safe: `content` is `string`
and the module also exports `metadata: { warnings: string[]; dependencies: string[] }`.
`metadata.dependencies` entries are project-root-relative POSIX paths — never
absolute host paths, because the metadata literal is embedded in production bundles.

## Build mode

`createMdsTransformer(mds, options, mode)` takes the `BuildMode` of the bundler build:
`'once'` or `'repeated'`. Give `'once'` only for a proven one-time build, such as a build with
no watch. A dev server, a serve, a watch and a build with no mode signal are `'repeated'`, and
each value other than `'once'` counts as `'repeated'`. With no `mode`, the build is
`'repeated'`. In a repeated build with a `network` option, the transformer makes one network
session (`createNetSession()` of `@mdscript/mds`) at its first transform and gives it to each
compile. If `mds` has no `createNetSession`, that transform fails before the compile. So an
effect method then also needs
`allowRepeatedMethods`, and the transformer sends an unchanged effect request once. The
transformer gives `network` to `compileFile` as given. The package exports the types
`BuildMode` and `EffectMethod`.

## LazyInit

`LazyInit<T>` is a single-init lazy value holder with concurrent-call deduplication
and retry-on-rejection semantics. It is exported for bundler plugin authors who need
the same guarantee.

```ts
import { LazyInit } from '@mdscript/bundler-utils';

// Factory is invoked at most once per successful resolution.
const lazy = new LazyInit(async () => {
  const mds = await import('@mdscript/mds');
  return createMdsTransformer(mds, options, mode);
});

// Concurrent calls share the in-flight promise; factory runs once.
const transformer = await lazy.get();

// Reset clears state; the next get() re-invokes the factory.
lazy.reset();
```

Key properties:

- **Single init**: factory is called exactly once until `reset()`.
- **Deduplication**: concurrent `get()` calls share the in-flight promise.
- **Retry on rejection**: a failed factory clears pending state so the next call retries.
- **TOCTOU safety**: a generation counter prevents stale in-flight results from
  overwriting state after `reset()`.

## Options

```ts
interface MdsPluginOptions {
  /** Variables available for interpolation in .mds templates. */
  vars?: Record<string, unknown>;
  /**
   * The network grant (the `NetworkOptions` of @mdscript/mds). Without it, nothing is
   * sent, and a URL data entry with no runtime value fails with `mds::network_denied`.
   * Its keys: `allow`, `allowImports`, `secrets`, `allowMethods`, `repeatedBuild`,
   * `allowRepeatedMethods` and `strictOrigins`.
   */
  network?: NetworkOptions;
}
```

## License

MIT
