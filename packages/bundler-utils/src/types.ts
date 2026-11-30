/**
 * Minimal interface for the MDS compiler API required by bundler plugins.
 * Both the native Node.js backend and the WASM backend satisfy this interface.
 *
 * Structural typing relationship: the real `@mdscript/mds` module namespace satisfies
 * this interface by duck typing — no explicit `implements` declaration is needed
 * because TypeScript's structural type system enforces compatibility at the
 * dynamic `import('@mdscript/mds')` call sites in transformer.ts.
 *
 * This interface intentionally omits `InitOptions` (the optional argument that
 * the real `init()` accepts) because bundler plugins always call `init()` with
 * no arguments. Widening the interface to include options the plugins never use
 * would couple bundler-utils to the full @mdscript/mds API surface unnecessarily.
 */
export interface MdsApi {
  /**
   * Compile a file at the given absolute path and return the compiled output. `session`
   * is a value of {@link MdsApi.createNetSession}: the compiles of one session are one
   * repeated build.
   */
  compileFile(
    path: string,
    options?: {
      vars?: Record<string, unknown> | undefined;
      network?: NetworkOptions | undefined;
      session?: unknown;
    },
  ): Promise<CompileResult>;
  /**
   * Make a network session: the record of the effect requests of a repeated build. This
   * is the `createNetSession` of `@mdscript/mds`; its value has no field that a plugin
   * reads. An older `@mdscript/mds` has none: a repeated build with a `network` option
   * then fails before its compile, and each other build compiles as before.
   */
  createNetSession?(): unknown;
  /** Initialize the compiler backend. Must be awaited before calling compileFile. */
  init(): Promise<void>;
}

/**
 * The build mode of a transformer. `'once'` is a one-time build: a bundler build with no
 * watch. `'repeated'` is each other build: a dev server, a watch, HMR, and a build whose
 * bundler gives no mode signal. In a repeated build, the compiles of the transformer
 * share one network session, so an effect method also needs the separate grant
 * `allowRepeatedMethods`.
 */
export type BuildMode = 'once' | 'repeated';

/** A single structured message from a messages-mode compile result. */
export interface Message {
  role: string;
  content: string;
}

/**
 * Discriminated compile result returned by the MDS compiler.
 * Branch on `kind` to access the appropriate payload.
 */
export type CompileResult = MarkdownResult | MessagesResult;

/** Compile result for a file that compiled to Markdown output. */
export interface MarkdownResult {
  kind: 'markdown';
  /** Rendered Markdown output string. */
  output: string;
  /** Non-fatal diagnostic messages produced during compilation. */
  warnings: string[];
  /**
   * Paths of every file transitively imported by the source. The native
   * backend emits absolute canonical paths; the WASM backend emits
   * project-root-relative POSIX paths — the transformer absolutizes them
   * at the boundary before they reach {@link TransformResult.dependencies}.
   */
  dependencies: string[];
}

/** Compile result for a file that compiled to structured chat messages. */
export interface MessagesResult {
  kind: 'messages';
  /** Structured chat messages produced from `@message` blocks. */
  messages: Message[];
  /** Non-fatal diagnostic messages produced during compilation. */
  warnings: string[];
  /**
   * Paths of every file transitively imported by the source. The native
   * backend emits absolute canonical paths; the WASM backend emits
   * project-root-relative POSIX paths — the transformer absolutizes them
   * at the boundary before they reach {@link TransformResult.dependencies}.
   */
  dependencies: string[];
}

/** The JavaScript module code emitted by the transformer and associated metadata. */
export interface TransformResult {
  /** The generated JavaScript module source code. */
  code: string;
  /**
   * ABSOLUTE paths of every file this transform depends on — a FUNCTIONAL
   * watch input: bundlers resolve relative paths against cwd in
   * `addWatchFile`/`addDependency`, so entries are always absolute (WASM
   * root-relative deps are absolutized at the transform boundary). The
   * emitted `metadata` literal carries project-root-relative POSIX paths
   * instead — never these absolute paths.
   */
  dependencies: string[];
  /** Non-fatal compiler warnings from this transform. */
  warnings: string[];
}

/** Options accepted by bundler plugin factories (Vite, Rollup, Webpack, etc.). */
export interface MdsPluginOptions {
  /** Runtime variables made available for interpolation in .mds templates. */
  vars?: Record<string, unknown> | undefined;
  /**
   * The network grant of each compile. With it, the URL data entries of a template are
   * sent to the origins that it allows. With no option, nothing is sent, and a URL data
   * entry with no runtime value fails with `mds::network_denied`. The `metadata` export
   * and the watched files never show a URL or a secret name. In a dev server, a watch or
   * a build with no mode signal, the compiles of one plugin share one network session,
   * so an effect method also needs `allowRepeatedMethods`.
   */
  network?: NetworkOptions | undefined;
}

/**
 * A compiler error formatted for consumption by a bundler's error reporting API.
 * Matches the error shape expected by Vite, Rollup, and Webpack loaders.
 */
export interface FormattedError {
  /** Human-readable error message, possibly multi-line (includes help text). */
  message: string;
  /** The module id (file path) that produced this error. */
  id?: string;
  /** 1-based source line number of the error, if available. */
  line?: number;
  /** 1-based source column number of the error, if available. */
  column?: number;
  /** Source code frame for inline display, if available. */
  frame?: string;
}

/**
 * One host secret of a {@link NetworkOptions}: its value and the allow item of the one
 * origin that it goes to. This is the `NetworkSecret` shape of `@mdscript/mds`.
 */
export interface NetworkSecret {
  /** The secret value. It goes only into a header of a request to `origin`. */
  value: string;
  /** The allow item of the one origin of the secret, such as `api.example`. */
  origin: string;
}

/**
 * An effect method: each request method other than GET and HEAD. This is the
 * `EffectMethod` of `@mdscript/mds`.
 */
export type EffectMethod = 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS';

/**
 * The network grant that a plugin gives to `compileFile`. This is the `NetworkOptions`
 * shape of `@mdscript/mds`. bundler-utils does not check the value: `compileFile`
 * checks it, and refuses an unknown key or a bad value.
 */
export interface NetworkOptions {
  /** 1 to 64 allow items, such as `api.example` or `http://127.0.0.1:8080`. */
  allow: readonly string[];
  /** The opt-in for a URL data entry of an imported module. `false` when absent. */
  allowImports?: boolean | undefined;
  /** At most 16 host secrets, by the name that a template header names. */
  secrets?: Readonly<Record<string, NetworkSecret>> | undefined;
  /**
   * The method grant: 0 to 5 effect methods, each named once. GET and HEAD need no
   * grant. An effect method is allowed only in the entry module, and an effect request
   * is sent once, after the other requests of its level.
   */
  allowMethods?: readonly EffectMethod[] | undefined;
  /**
   * The mark of a repeated build. In a repeated build ({@link BuildMode}), the network
   * session of the plugin sets the mark, whatever this value is. In a one-time build,
   * the value goes to `compileFile` as given.
   */
  repeatedBuild?: boolean | undefined;
  /**
   * The separate grant of the effect methods in a repeated build. With it, an unchanged
   * effect request of one plugin gets its recorded answer and is not sent again.
   */
  allowRepeatedMethods?: boolean | undefined;
  /**
   * The strict origin option: a request with a secret header or an effect method fails
   * with `mds::network_denied` when it references a runtime value or a URL entry of
   * another origin. `false` when absent.
   */
  strictOrigins?: boolean | undefined;
}
