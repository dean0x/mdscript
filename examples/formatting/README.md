# Formatting with `mds fmt`

`mds fmt` adjusts whitespace in MDS source. It keeps [MDS comments](../../spec.md#comments).
See [the safety gate](#the-safety-gate) for the checks on a rewrite.

> **Upgrading a legacy project?** Run `mds lint --fix` first to auto-migrate
> `{x}` → `{{x}}` interpolation syntax (the `legacy-interpolation` rule), then
> run `mds fmt` to normalize formatting. `mds fmt` itself performs no legacy
> detection — the migration step is always `mds lint --fix` first.

[`demo.mds`](demo.mds) is a complete, already-formatted template. It is checked
in **fmt-clean**, so `mds fmt --check examples/formatting/demo.mds` exits `0`.

[`needs-formatting/`](needs-formatting/) holds a deliberately-unformatted
fixture. `mds fmt --check examples/formatting/needs-formatting/` exits `1`
**by design** — that is the point. The fixture compiles cleanly but has trailing
whitespace on two directive lines and extra blank lines at EOF, which the
formatter removes. See [needs-formatting/ (exits 1 by design)](#needs-formatting-exits-1-by-design).

## What it changes

- **CRs** — Removes CRs outside raw `@message` and `@define` content.
- **Directive and comment lines** — Removes CRs and trailing whitespace, even in those bodies. Keeps the lines in the source.
- **Final newline** — Sets exactly one final LF. An empty or whitespace-only source gives 0 bytes.

## What it preserves

- **Body text** — Keeps trailing whitespace, such as two spaces for a Markdown hard line break.
- **Interior blank lines** — Keeps blank lines in the body, frontmatter and code fences.
- **Raw `@message` and `@define` content** — Keeps the original bytes, except on directive and comment lines.

## Try it

All commands below are run from the repository root.

```bash
# Show the already-formatted demo is clean (exit 0, writes nothing)
mds fmt --check examples/formatting/demo.mds

# Show the deliberately-unformatted fixture would change (exit 1)
mds fmt --check examples/formatting/needs-formatting/

# Preview pending changes as a unified diff (writes nothing)
mds fmt --diff examples/formatting/needs-formatting/unformatted.mds

# Format every .mds under a directory, INCLUDING _partials
mds fmt examples/formatting/

# Read-only gate for CI: exit 1 if anything under the tree would change
mds fmt --check examples/

# Filter mode: format from stdin to stdout (creates no file)
printf '@if ready:   \nGo\n@end\n' | mds fmt -
```

## needs-formatting/ (exits 1 by design)

`needs-formatting/unformatted.mds` is a template that compiles cleanly
(`mds build examples/formatting/` exits `0`) but has two formatting issues
that `mds fmt` fixes automatically:

1. **Trailing whitespace on directive lines.** `@if audience == "technical":`
   and `@end` each have three trailing spaces. The formatter strips them
   (R4) because the parser discards trailing whitespace on directive lines
   before matching — removing it is provably output-preserving.

2. **Extra trailing blank lines at EOF.** Two blank lines follow `@end`.
   The formatter trims the file's trailing edge to exactly one `\n` (R2),
   matching the compiler's own trailing-edge normalisation.

Running `mds fmt --diff` on the file produces this output (trailing spaces on
the `-@if` and `-@end` lines are present but invisible in most renderers):

```console
$ mds fmt --diff examples/formatting/needs-formatting/unformatted.mds
--- examples/formatting/needs-formatting/unformatted.mds
+++ examples/formatting/needs-formatting/unformatted.mds
@@ -5,8 +5,6 @@
 
 # {{role}} checklist
 
-@if audience == "technical":   
+@if audience == "technical":
 Include code samples and API references.
-@end   
-
-
+@end
```

`--diff` writes to **stdout** and exits `0` (preview only, no files written).

### Idempotence

Running the formatter a second time produces no changes. Verify using the stdin
path so no file on disk is modified:

```console
$ mds fmt - < examples/formatting/needs-formatting/unformatted.mds | mds fmt --check -
```

Exit `0`, no output — the formatted result is already clean, so the second pass
finds nothing to change.

### Build check

```console
$ mds build examples/formatting/needs-formatting/
Compiled to examples/formatting/needs-formatting/unformatted.md
1 built, 0 failed
```

Exit `0` — formatting issues are invisible to the compiler. The fixture is valid
MDS; only `mds fmt` cares about trailing whitespace or extra blank lines.

## Stdin path

`mds fmt -` formats standard input and writes the result to standard output. No
file is created or modified:

```console
$ printf '@if ready:   \nGo\n@end\n' | mds fmt -
@if ready:
Go
@end
```

Trailing whitespace is stripped from the directive line; exactly one final
newline is emitted. The idempotence check above uses this path to verify a
second pass finds nothing to change.

## The safety gate

The formatter checks the order and text of directive and comment lines after the permitted whitespace changes.
That check cannot detect a comment that moves across ordinary prose. The formatter copies lines in place.

The gate compares compiled output when available. If data is pending or a later compile step fails, it compares token structure.
A failed rewrite check gives `mds::formatter_invariant` and leaves the file intact.
Use `mds fmt --diff` to review the source edits. Use `mds diff` to compare compiled output from two revisions.

## Exit codes

| Situation | Exit |
|-----------|------|
| Formatted OK / already clean / diff preview | `0` |
| `--check` found a file that would change, or a syntax / safety-gate error | `1` |
| File not found / not `.mds` / I/O / invalid UTF-8 | `2` |
| Source exceeds the size cap | `3` |

`mds fmt --check examples/formatting/needs-formatting/` exits **`1` by design** —
`unformatted.mds` is intentionally left unformatted to demonstrate the formatter.
`mds fmt --check examples/formatting/` and `mds fmt --check examples/` also exit
**`1`** for the same reason.

## Channel discipline

Formatted content (stdin filter mode) and `--diff` output go to **stdout**; all
status lines, summaries, and errors go to **stderr**. `-q` / `--quiet` suppresses
status and summaries but never errors, and never changes exit codes.
