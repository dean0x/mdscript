---
feature: release-pipeline
name: Release pipeline gates (release.yml, verify-pr-checks.mjs, gate specs)
description: "Use when changing release.yml or ci.yml jobs, required contexts, the pre-merge verifier, WASM size limit, Alpine probe exports or wheel builds. Keywords: TIER_B_EXPECTED_SKIPPED, RELEASE_SURFACE, maturin."
category: architecture
directories: [.github/workflows, .github/actions, scripts, scripts/__test__]
created: 2026-09-07
updated: 2026-12-12
---

# Release Pipeline Gates

## Rules

- **KB-AP-1** Do not skip a PR-inapplicable job with a job-level `if:`: its `skipped` result fails the pre-merge verifier. Put the guard on the step.
- **KB-AP-2** Do not add a tag or dispatch guard to a `release.yml` job and not add its name to `TIER_B_EXPECTED_SKIPPED`: each branch dry run then fails the verifier.
- **KB-AP-3** Do not add a `needs:` edge to `publish-crates` without a `result == 'success'` term in its `if:`: the `!cancelled()` opener lets a failed dependency through.
- **KB-AP-4** Do not SHA-pin `pypa/gh-action-pypi-publish`: GHCR has no image for a tag object SHA. Pin a `vX.Y.Z` tag. SHA-pin all other third-party actions.
- **KB-AP-5** Do not remove `with: key:` from a matrix rust-cache step: the legs restore the target files of other legs (spec S20).
- **KB-AP-6** Do not set a `CARGO_TARGET_*_MUSL_LINKER` value: cargo-zigbuild yields to it, and the musl build silently goes back to the old linker (spec S22).
- **KB-AP-7** Do not install a pinned cargo binary after `Swatinem/rust-cache`: on a warm cache the step removes it, and napi then installs an unpinned one.
- **KB-AP-8** Do not write `${{` in a `run:` comment: the workflow becomes invalid and runs zero jobs, and the local YAML linters pass it.
- **KB-AP-9** Do not change the napi addon exports and not change `EXPECTED_EXPORTS` in `scripts/musl-load-probe.cjs`: both Alpine load tests stop the release. The `Alpine load probe` test in `crates/mds-napi/__test__/index.spec.mjs` pins the list.
- **KB-AP-10** Do not move the aarch64 glibc wheel leg to a manylinux 2_28 container to fix a C build: the wheel tag changes. Keep `CFLAGS_aarch64_unknown_linux_gnu` on `Build wheel`.
- **KB-AP-11** Do not set or judge the WASM size limit from a local build: only the CI-measured size counts.
- **KB-AP-12** Do not use the whole-protection `PUT` to change required contexts: it resets the fields that it does not send. PATCH only `required_status_checks`.
- **KB-AP-13** Do not test the musl addon through `@mdscript/mds`, or from a fixture with a `.node` file beside `index.js`: the test passes and does not reach the native addon.
- **KB-INV-1** The release concurrency group keeps `cancel-in-progress: false`: a cancelled run looks non-failing and can leave a partial publish.
- **KB-INV-2** `RELEASE_SURFACE` in `verify-pr-checks.mjs` and `on.pull_request.paths:` in `release.yml` are the same set (spec S10).
- **KB-INV-3** A required `ci.yml` job is in three places: the workflow, branch protection and `EXPECTED_CONTEXTS`, with the length assertion in `verify-pr-checks.spec.mjs`.
- **KB-INV-4** `WASM_SIZE_LIMIT` has the same value in `ci.yml` and `release.yml` (`scripts/__test__/wasm-build-parity.spec.mjs`). Raise it only in a separate PR with a written reason.
- **KB-INV-5** Each absence gate has a planted positive control and a non-vacuity floor: a gate that asserts only absence passes vacuously.
- **KB-INV-6** Every failure that can stop a release occurs before the first permanent registry write: `publish-crates` needs the build, rehearsal and Alpine load jobs.
- **KB-INV-7** Every spec that `npm run test:gates` runs is buildless: it runs in `version-gate`, which has no build step.
- **KB-INV-8** Analysis contexts such as CodeQL are not required contexts: do not add them to branch protection or to `EXPECTED_CONTEXTS`.

## Overview

The release pipeline is a single coordinated tag-push that ships every language surface
simultaneously: two Rust crates (crates.io), nine npm packages, and one Python wheel
matrix (PyPI). All live in `.github/workflows/release.yml`. The same workflow has two
rehearsal entry points: `pull_request` for release-surface PRs and
`workflow_dispatch` for branch dry runs. The dry run checks the registries and
builds the release artifacts. The publish steps first run on a release tag,
except for the opt-in TestPyPI job.

`scripts/verify-pr-checks.mjs` is the mandatory pre-merge gate for EVERY PR; it asserts
that every required context is `completed+success` and emits the exact `gh pr merge`
command to use verbatim. Adding a job to either workflow is a multi-place change (see
the three-place rule below). `scripts/__test__/release-auth-probe.spec.mjs` and
`scripts/__test__/verify-pr-checks.spec.mjs` enforce those multi-place rules as
CI-checked specs.

## System Context

```
push.tags v*      ─┐
workflow_dispatch  ├─→  release.yml  →  registries (crates.io, npm, PyPI)
pull_request       ─┘                   (publish jobs tag-guarded / input-guarded)
```

Three entry points, one workflow:

- **`push.tags v*`** — full coordinated release; all eleven jobs run.
- **`workflow_dispatch`** — dry run; five publish jobs are `skipped` (tag guard fails). Add
  `-f testpypi=true` to also trigger the `publish-testpypi` opt-in leg.
- **`pull_request` (path-filtered)** — rehearsal only; paths filter is the release surface
  (see RELEASE_SURFACE below). Publish jobs report `skipped`. The mandatory verifier
  REQUIRES the three `RELEASE_SURFACE_CONTEXTS` jobs to be `completed+success`.

`concurrency: release-${{ github.ref }}` with `cancel-in-progress: false` is load-bearing
(KB-INV-1): a run cancelled mid-sequence reads as non-failing, and it can leave a
partial-publish state between `cargo publish` and `npm publish`.

## Component Architecture — Twelve Jobs and Their DAG

```
credential-probe → version-gate
  ├─→ build-napi (7 legs)  ─→ stage-and-verify-napi ─→ load-test-musl-arm64 ─┐
  └─→ build-python (8 legs) ─→ rehearse-publish-python ──────────────────────┤
                                └─→ publish-testpypi     │ (dispatch+input only)
                                                          ↓
                                              publish-crates  (tag only)
                                                ↓           ↓
                                           publish-npm   publish-python  (tag only)
                                                └────────────┘
                                                      ↓
                                               github-release  (tag only)
```

Job details:

| Job id | Display name | Guarded by | Needs |
|---|---|---|---|
| `credential-probe` | Credential probe | no job guard; PR notice only | — |
| `version-gate` | Version gate | no job guard | credential-probe |
| `build-napi` | Build napi (...) | nothing | version-gate |
| `stage-and-verify-napi` | Stage + verify platform packages | `build-napi` must pass | build-napi |
| `load-test-musl-arm64` | Alpine load test (linux-arm64-musl) | unguarded, not-cancelled + `needs.stage-and-verify-napi.result == 'success'` | stage-and-verify-napi |
| `build-python` | Build Python (...) | nothing | version-gate |
| `rehearse-publish-python` | Rehearse PyPI publish (no upload) | nothing | build-python |
| `publish-testpypi` | Publish to TestPyPI (rehearsal) | `workflow_dispatch && inputs.testpypi` | build-python, rehearse-publish-python |
| `publish-crates` | Publish to crates.io | `startsWith(ref, 'refs/tags/v')` | version-gate, stage-and-verify-napi, load-test-musl-arm64, build-python, rehearse-publish-python |
| `publish-npm` | Publish to npm | `startsWith(ref, 'refs/tags/v')` | stage-and-verify-napi, publish-crates |
| `publish-python` | Publish to PyPI | `startsWith(ref, 'refs/tags/v')` | build-python, rehearse-publish-python, publish-crates, publish-npm |
| `github-release` | GitHub Release | `startsWith(ref, 'refs/tags/v')` | publish-crates, publish-npm, publish-python |

`load-test-musl-arm64` proves the `linux-arm64-musl` addon dlopens on `node:22-alpine`
(the readelf gate proves ELF metadata but not runtime loadability — a missing NEEDED
entry like `libunwind.so.1` is invisible to readelf). The x64 equivalent
runs as the last step of `stage-and-verify-napi` after the staged artifact upload, so
an x64 failure never suppresses the artifact; `load-test-musl-arm64` is skipped when
x64 fails (both are re-run together after the fix). Both load tests copy
`scripts/musl-load-probe.cjs` into the fixture and run it in the container (see
"Alpine load probe — export list" below).

Key ordering constraints:
- `version-gate` checks both NOTICE files in a read-only job on all release events (#136).
  The CI-history floor `MIN_CI_JOBS` in that step mirrors the count of required contexts on `main`; change it when the required set changes.
- `build-python` checks the sdist NOTICE before it uploads the archive (#136).
- `stage-and-verify-napi` adds `LICENSE` and `NOTICE` to seven platform packages and checks their pack lists before A3 (#136).
  `publish-npm` repeats the list check before the A3 re-run. No step separates the two npm publishes.
- `publish-crates` blocks on `rehearse-publish-python`: a failed OIDC exchange aborts before the irreversible crates.io write. Tag-guarded steps are the least-tested lines, because a dry run skips each `if:` guard; give each guarded step a dispatch-mode path that runs the same check.
- `publish-crates` blocks on `build-python`: a Python wheel build failure aborts before ANY registry write (KB-INV-6). crates.io and npm forbid unpublish, so the release must stay re-runnable to completion on the same tag.
- `publish-python` blocks on `publish-crates` AND `publish-npm`: PyPI is last because it is the only surface with OIDC revocability; losing npm is less recoverable than losing PyPI.
- `github-release` is gated on all three publish jobs; a partial failure leaves no Release page. Each tag that reached a registry still gets a GitHub Release: backfill the page by hand (RELEASING.md recovery table).

## Component Interactions — RELEASE_SURFACE and the Three-Place Rule

The `pull_request` trigger fires on exactly six paths (the **release surface**):

```
.github/workflows/release.yml
.github/actions/**
crates/mds-napi/**
crates/mds-python/**
scripts/verify-napi-names.mjs
scripts/musl-load-probe.cjs
```

`crates/mds-core/**`, `Cargo.toml`, and `package.json` are excluded on purpose: they change
on most PRs and `ci.yml` already covers them. A dependency sweep that does not touch these
six paths still needs a manual `workflow_dispatch` dry run.

`scripts/verify-pr-checks.mjs` exports `RELEASE_SURFACE` (the same list) and spec S10 in
`release-auth-probe.spec.mjs` asserts set-equality between the two. They must be kept in
sync whenever the `on.pull_request.paths:` list changes.

**Three places for a required `ci.yml` job**:

1. The workflow file itself.
2. Branch protection (17 required contexts after #136). Use the scoped
   `required_status_checks` PATCH in RELEASING.md, "Adding a required CI context".
3. `EXPECTED_CONTEXTS` in `scripts/verify-pr-checks.mjs`.

Update the length assertion in `verify-pr-checks.spec.mjs` for each new required job.
For a `release.yml` job that runs only on a tag or opt-in dispatch, update
`TIER_B_EXPECTED_SKIPPED` instead. Do not add that job to branch protection.

**The three-place rule in practice (v0.5.0 Wave 1, #147)**: the `rust-windows` job (`Rust — clippy, test (windows-latest)`) is the first `ci.yml` job added under the three-place rule with a written procedure: `EXPECTED_CONTEXTS` first (Tier A+ = 5, spec length assertion 4 → 5) in the PR that adds the job, so the job gates that PR before protection knows it; then — with the head fully green, immediately before merge — save protection JSON, PATCH only `required_status_checks` (`checks[]` with `app_id` 15368, `strict` unchanged, never the whole-protection PUT), GET-verify 16 contexts and `enforce_admins: false`; roll back from the saved JSON if the merge slips, because until the job is on `main` every open PR (Dependabot included) runs the old `ci.yml` and cannot report the new context. RELEASING.md "Adding a required CI context" is the runbook.

**Step-level guard rule (2026-09-06, KB-AP-1)**: On a PR-triggered release run,
disable PR-inapplicable behaviour at **step** level, never at **job** level. Any job present
on a PR head must run through to `conclusion=success` — a job-level `if:` that produces
`conclusion=skipped` for an unlisted name hard-fails the mandatory verifier on the PR that
adds the trigger. The CI-history gate in `version-gate` is the concrete example: it uses a
step-level `if: github.event_name != 'pull_request'` with a `::notice::` sibling, because
a job-level skip would make `Version gate` report `skipped` and break the verifier.

## Component Interactions — `verify-pr-checks.mjs` Tier System

The verifier reads check-run name, status, conclusion, and check-suite identity — one
bounded `GET /actions/runs?head_sha=` call maps each check-suite id to its workflow file
(D-PR8, #341). The verifier exits 2 when that run-list cannot be enumerated.

| Tier | Membership | Passing condition |
|---|---|---|
| **Tier A** (required) | The contexts that the branch protection API returns (17 after #136) | `completed+success` |
| **Tier A+ (local)** | `EXPECTED_CONTEXTS` (6 entries): `Source hygiene`, `Python — build & test`, `examples/ gitignore coverage`, `Python — wheel install smoke`, `Rust — clippy, test (windows-latest)`, `Rust — cargo-deny licenses, bans, sources` | `completed+success`, presence required even before branch protection lists the context |
| **Tier B** | Everything else | `completed+success`; `skipped` tolerated ONLY for the five names in `TIER_B_EXPECTED_SKIPPED` AND only when the check-run belongs to a `release.yml` check suite |

`TIER_B_EXPECTED_SKIPPED` (5 names):
- `Publish to crates.io`
- `Publish to npm`
- `Publish to PyPI`
- `GitHub Release`
- `Publish to TestPyPI (rehearsal)`

Any `skipped` conclusion under any other name, or for a name in the list whose check-suite
is NOT a `release.yml` run, fails Tier B. Any `cancelled`, `neutral`, `in_progress`, or
`queued` conclusion fails regardless of name: a cancelled run reads as non-failing, and
`--admin` merges bypass the required checks, so the verifier is the only remaining gate. A Tier-B-only rejection
(e.g. an advisory CodeQL `neutral`) must be adjudicated against the required-context set
before it is believed — it is never license to merge unverified.

**CodeQL is not a required context (KB-INV-8).** `main` requires the repo-owned `ci.yml`
contexts. Third-party and analysis contexts (CodeQL, Snyk) report, but they are
deliberately not required, so a vendor outage cannot block a merge (RELEASING.md,
"Branch protection"). `EXPECTED_CONTEXTS` does not name CodeQL. The suite mapping keeps
only runs whose path is `release.yml`, so the dynamic CodeQL run never adds a suite id to
the Tier B skip allowance.

**D-PR7 release-surface presence check**: When any changed file matches `RELEASE_SURFACE`,
the verifier additionally requires `Version gate`, `Stage + verify platform packages`, and
`Rehearse PyPI publish (no upload)` to each be `completed+success`. These are attributed
by suite — the check-run must belong to a `release.yml` run; any event counts. All runs
under each name must pass (duplicate names = all-must-pass).

`Alpine load test (linux-arm64-musl)` (`load-test-musl-arm64`) is a Tier-B-binding
unguarded check-run on release-surface PRs — it reaches `conclusion=success` on every PR
and dispatch run. It is deliberately NOT listed in `RELEASE_SURFACE_CONTEXTS` (the 2026-09
verifier fixtures predate it); spec S21 pins its existence, runner, guard shape, wiring,
and step order instead. It is not a branch-protection required context.

**Dependency advisory check (#136).** `.github/workflows/deny-advisories.yml` runs on a
schedule, on manual dispatch, and on pull requests with dependency changes. Its pull request
paths are `Cargo.lock`, `**/Cargo.toml` (also the root manifest), `deny.toml`, and the workflow
file. The verifier tests both paths of a renamed file against `DEPENDENCY_SURFACE`.
For a match, it requires `Rust — cargo-deny advisories` from that workflow on the pull
request head. Tier B requires the run to complete with success. This context is not in branch protection. The release CI-history
check reads only `ci.yml` runs, so it does not require an advisories run.

The verifier prints `gh pr merge N --squash --admin --match-head-commit <sha>` on PASS.
Always use this command verbatim — confirm the current branch resolves to the intended PR
before running it (the command names a SHA but not a PR; `gh pr merge` re-resolves the
subject from the current branch at execution time).

## Integration Patterns — Gate Details

### credential-probe

On tag push and manual dispatch, this job runs `npm whoami`, checks the crates.io
input, and checks the PyPI trusted publisher. On a PR run, only its notice step
runs. The npm and crates.io publish steps receive only the registry inputs that
they use.

### version-gate

This job runs after `credential-probe` passes. The CI-history step skips PR runs
because `github.sha` is the merge commit, not the branch head. A notice step runs
instead.

Checks in order:
1. Reject fork and Dependabot PRs on the release surface.
2. Check release manifests and workspace member versions in both lockfiles.
3. Check tracked source for hazardous codepoints.
4. Run `npm run test:gates` (10 spec files, 326 tests on 2026-11-23).
5. On tag push or manual dispatch, require a successful `CI` run for the selected SHA.

The `source-hygiene` job in `ci.yml` also runs `verify-versions.mjs` on each PR.
`scripts/release-manifest.mjs` lists the workspace members that the check covers.
The check does not examine transitive versions. `bump-version.mjs` updates both
lockfiles without a package manager run.

Because `npm run test:gates` runs inside `version-gate`, a malformed pin (e.g. a commit SHA
instead of a `vX.Y.Z` tag) causes `Version gate` to fail before the rehearsal job ever runs.

**Fork and Dependabot PRs**: On a release-surface PR, `Version gate` exits 1 if
`GITHUB_ACTOR` or `PR_AUTHOR` (`pull_request.user.login`) is `dependabot[bot]`,
if `IS_FORK` is `true`, or if `HEAD_REPOSITORY` (`head.repo.full_name`) is not
`GITHUB_REPOSITORY`. An empty head repository therefore fails closed. Spec S31 has
one mutation control for each condition. The step does not use
registry inputs. Replace the PR with a maintainer PR. Changes outside the release
surface do not start this workflow on a PR.

### rehearse-publish-python — Four Gates with Positive Controls (KB-INV-5)

`rehearse-publish-python` holds `permissions: contents: read` — no `id-token: write`, so it
structurally cannot upload even if an upload step were re-introduced. It NEVER `uses:` the
`pypa/gh-action-pypi-publish` action (the action has no dry-run input; a draft that wired
`dry-run: true` attempted a real upload from a PR).

Four gates, each with an in-step positive control:

1. **Pin shape** (`Gate 1/4`): exactly one distinct `pypa/gh-action-pypi-publish@` ref in the
   file, must match `^v\d+\.\d+\.\d+$`. Controls reject the commit sha `dc37677b…` and the
   annotated tag object sha `a892a5a6…`.
2. **Anonymous GHCR manifest probe** (`Gate 2/4`): control ref must return HTTP 404 +
   `MANIFEST_UNKNOWN`; pin must return HTTP 200.
3. **`docker pull`** (`Gate 3/4`): control tag must fail with manifest-unknown; real pull
   bounded to 3 attempts.
4. **`twine check`** (`Gate 4/4`): all 8 distributions checked via `docker run --rm --network
   none --entrypoint twine <image> check` using the image's own twine (7.0.0 at v1.14.2 and v1.14.3; no
   `--strict`). Includes a corrupt-wheel positive control.

The gate asserts 7 wheels + 1 sdist are present before running (non-vacuity guard).

### GHCR image rule for pypa/gh-action-pypi-publish (KB-AP-4)

This action resolves `github.action_ref` to `ghcr.io/pypa/gh-action-pypi-publish:<ref>`.
GHCR holds images for release tags (`v1.14.3`) and commit SHAs on release branches, but
**never** for annotated tag objects (the v0.4.1 failure: `a892a5a6` was the tag object sha,
not the commit sha `dc37677b`). Both look like valid git refs but only one resolves to a
Docker image.

Policy: use a `vX.Y.Z` release tag pin for this one action. All other third-party actions
stay commit-SHA-pinned: that is the general rule, and a Docker-trampoline action is the one exception.

### publish-testpypi (opt-in)

Triggered only by `workflow_dispatch` with `-f testpypi=true`. Publishes to
`https://test.pypi.org/legacy/` with `skip-existing: true` and `attestations: true`. Requires
a separate trusted publisher on test.pypi.org (project `markdown-script`, owner `dean0x`,
repo `mdscript`, workflow `release.yml`, environment blank). A missing record causes
`Trusted publishing exchange failure: invalid-publisher`. The pending publisher expires ~30
days unused.

### publish-crates — Irreversibility and Ordering (KB-INV-6)

The first successful crates.io publish is the first permanent registry change.
`Publish mds-core` accepts a version that already exists. The crates.io index
poll has a bound of 20 attempts. In `publish-npm`, `napi prepublish` tolerates
E403 for platform packages, and `publish_if_absent` skips versions that npm can
already find. After a partial release, rerun the failed jobs on the same tag.

### build-python — wheel cache setup (#351)

Linux wheel containers supply Rust. `build-python` installs Rust on the host
for macOS and Windows wheels only. Each wheel cache key includes the target and
container flavor. The source distribution does not use the cache.

In `maturin-action` v1.51.0, the purge checks `debugBuildDir` instead of
`releaseBuildDir`. It misses proc-macro files in `target/release/deps`
([upstream issue](https://github.com/PyO3/maturin-action/issues/476)). Keep the
host install guard and per-leg keys. Revisit them only after an upstream fix
ships and a release rehearsal with that fix passes. Confirm the cache hit in a
second run in the same cache scope.

### build-python — aarch64 glibc wheel and ring (KB-AP-10)

`mds-python` depends on `mds-fetch`, and `mds-fetch` uses `rustls` with the `ring`
provider (root `Cargo.toml`). Thus each wheel leg compiles the C and assembly code of
ring. The `aarch64-unknown-linux-gnu` leg builds in the manylinux 2_17 cross container.
Its C cross compiler does not define the ACLE macro `__ARM_ARCH`, and the ring assembly
stops without it. Thus the `Build wheel` step sets
`CFLAGS_aarch64_unknown_linux_gnu: -D__ARM_ARCH=8` (the ARMv8 value).

- The target suffix in the variable name limits it to that target. No other leg reads it.
- `maturin-action` passes `CFLAGS*` variables into its container (the step comment
  records this).
- Do not move the leg to manylinux 2_28 to get a newer compiler: the matrix `plat-tag`
  `manylinux_2_17_aarch64` then changes, and the wheel tag changes with it.
- `crates/mds-fetch/**` and the root `Cargo.toml` are not on the release surface. A PR
  that changes ring or its build does not start `release.yml`. Run a `workflow_dispatch`
  dry run to build the wheels before the merge.

### build-napi — musl legs with cargo-zigbuild (#339)

Both musl matrix entries (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`) use
`napi build --platform --release --target <triple> --no-js -x`. The `-x` flag instructs
`@napi-rs/cli` 3.8.6 to run `cargo zigbuild` instead of `cargo build` for non-Windows targets;
it cannot be combined with `--use-napi-cross`.

**cargo-zigbuild 0.23.0** is pinned via `taiki-e/install-action` at SHA
`5b4d68e2e660441203ab128a23676f1e4faf1532` (= v2.86.3, composite action; SHA pin is correct
by the general rule of KB-AP-4) with `tool: cargo-zigbuild@0.23.0`, `fallback: none`, placed BEFORE
`Swatinem/rust-cache`. Step ordering in `build-napi` (musl legs):

| Index | Step | Purpose |
|---|---|---|
| 3 | `Install cargo-zigbuild (pinned)` | SHA-pinned taiki-e/install-action, `fallback: none` |
| 4 | `Swatinem/rust-cache` | `key: matrix.settings.target` (KB-AP-5, S20) |
| 5 | `Install zig` | SHA-pinned mlugg/setup-zig, version 0.16.0 |
| 6 | `Assert cargo-zigbuild is the pinned version` | `cargo help zigbuild` + `cargo-zigbuild --version` + 0.23.0 check |
| 9 | `Verify no lingering musl linker export or wrapper (no-op detector)` | reads MUSL_LINKER env vars in `[ -z ]` guards; asserts the wrapper cache absent |
| 10 | `Build addon` | `npx napi build … -x` |
| 11 | `Assert cargo-zigbuild 0.23.0 wrappers were generated` | finds `zigcc-*` under the wrapper cache and re-asserts `cargo-zigbuild --version` |
| 12 | `Assert musl artifact links musl, not glibc` | readelf + ALLOWED_NEEDED allowlist |

cargo-zigbuild 0.23.0 owns the full linker-arg filter (`--fix-cortex-a53-843419`,
`--no-undefined-version`, `-lgcc_s` to `-lunwind`, self-contained musl CRT skip, response
files) — all of it in `src/zig.rs` (0.23.0 has no `src/zig/` directory; the filter lives
around `run_filter_one`). Its CI tests zig 0.16.0; nothing in 0.23.2–0.23.4 touches
x86_64/aarch64 musl. Bumping zig OR cargo-zigbuild is a deliberate, paired decision.

Wrapper cache layout (verified against 0.23.0's `cache_dir()` in `src/zig.rs`):
`${XDG_CACHE_HOME:-$HOME/.cache}/cargo-zigbuild/0.23.0/wrappers/<exe-hash>/zigcc-<target>-<hash>.sh`
(plus `zigcxx-…`, `zigranlib.sh`, and `ar`/`lib` symlinks). Both the pre-build absence
check and the post-build presence check resolve the root with `${XDG_CACHE_HOME:-$HOME/.cache}`
so they name the directory cargo-zigbuild actually writes; the post-build `find` is
recursive because of the `wrappers/<exe-hash>/` level. Spec S22 pins the XDG-aware form
(a hard-coded `$HOME/.cache` path is rejected, with a planted control).

The readelf gate uses `ALLOWED_NEEDED='libc\.so|libgcc_s\.so\.1'` with a planted
`libunwind.so.1` positive control (spec S22, KB-INV-5). Spec S22 asserts the
ALLOWED_NEEDED assignment literal (not a comment) contains both patterns.
The expected DT_NEEDED set for a dynamic musl cdylib is just `libc.so`; `libgcc_s.so.1`
is tolerated because `node:22-alpine` ships it. `libunwind.so.1` is the control precisely
because cargo-zigbuild rewrites `-lgcc_s` to `-lunwind` and zig links its own libunwind
into the artifact — a `libunwind.so.1` DT_NEEDED would mean a shared object Alpine does
not ship, invisible to readelf and fatal at dlopen. The allowlist has not yet been observed
against a real cargo-zigbuild-linked artifact; the first dry run is where it earns its keep,
and the Alpine load tests (#340) are the acceptance instrument for any linkage delta.

### Alpine load probe — export list (KB-AP-9)

`scripts/musl-load-probe.cjs` runs inside `node:22-alpine` for `linux-x64-musl` (the last
step of `stage-and-verify-napi`) and for `linux-arm64-musl` (`load-test-musl-arm64`).
Step 6 loads the addon and compares `Object.keys(addon).sort().join(',')` with the
literal `EXPECTED_EXPORTS`. A difference stops the job, and thus the release. The list
holds the compile, check and lint functions, the step API (`compileStep`,
`compileFileStep`, `send`, `checkNetwork`, `netLimits`) and the `NetRequest` class (13
names on 2026-11-29). The sorted order puts the upper-case class name first.

- A change to the napi exports must change this list in the same change.
- The `Alpine load probe` test in `crates/mds-napi/__test__/index.spec.mjs` reads the
  literal with a regex (`const EXPECTED_EXPORTS =`, then one quoted string, then `;`) and
  compares it with the exports of the built addon. Keep the list as one quoted string: a
  concatenation does not match the regex, and the test fails.
- The probe is on the release surface, so a PR that changes only the probe runs both
  load tests.

### GitHub expression preprocessor trap

GitHub's expression preprocessor scans `run:` block text **including shell comments** without
skipping them. A comment containing the literal characters `${{` (even `${{ }}`) makes the
entire workflow invalid with "An expression was expected", producing a zero-job run that
completes in the same second. `js-yaml`, `actionlint`, and `@action-validator/cli` all pass
such a file. Never write `${{` in comments; describe it in words.

### Pack contents gate — source maps and WASM license files

`scripts/verify-pack-contents.mjs` + `scripts/__test__/verify-pack-contents.spec.mjs`
(added in PR #402, commit d3646a4) assert that no publishable npm package ships a
dangling `.map` file. Root cause: all six TS packages inherit `sourceMap`/`declarationMap`
from `tsconfig.base.json`; every emitted map's `sources` entry pointed at `../src/*.ts`,
which no package's `files` allowlist ships and no map embedded via `sourcesContent` —
roughly 27% of unpacked tarball size was unusable dead weight. PR #402 set both
`sourceMap` and `declarationMap` to `false` in `tsconfig.base.json`; this gate makes the
absence durable so a future tsconfig edit (or a package-specific override) cannot
silently reintroduce the maps.

The first two checks apply to all eight publishable workspaces in `WORKSPACES`.
The third check applies only to the WASM workspace.

1. No packed file entry (`npm pack --dry-run --json -w <workspace>`, via `spawnSync`
   with an argv array — no shell) ends in `.map`.
2. No packed `.js`/`.cjs`/`.mjs`/`.d.ts`/`.d.cts`/`.d.mts` file contains a
   `sourceMappingURL=` trailer — a map file can be pruned from `files` while the
   comment pointing at it still ships, so this check is independent of check 1.
3. The WASM package must include root `LICENSE` and `NOTICE` entries (#136).

Each workspace's on-disk directory is resolved via `npm exec -w <workspace> -- node -e
"process.stdout.write(process.cwd())"` (avoids re-deriving the workspaces glob), and
every packed path is passed through a `resolveSafePath` traversal guard before being
read — a path that resolves outside the workspace directory is reported as a hit with a
reason and never opened.

Non-vacuity floors (`summarize()`): `MIN_PACKAGES = 8` (the exact publishable set — a
lower count means a workspace was skipped, e.g. `npm pack` failed silently) and
`MIN_FILES_CHECKED = 40` (comfortably below the 59 trailer-candidate files the 8
packages pack today, so routine content drift never trips it — only a broken/empty scan
does).

The gate is wired into `ci.yml`'s `js` job as the "Pack-contents gate (no source maps)"
step, guarded `if: matrix.os == 'ubuntu-latest'` (the check inspects committed tsconfig
output, not platform-specific binaries, so it is host-independent — running it on all
three OSes would be redundant), placed AFTER the native addon build, the WASM build, and
`Build TS packages`, so every one of the 8 workspaces is actually built and packable by
the time the gate runs.
The `publish-npm` job also runs this gate after the build and before any npm upload (#136).

**Hermetic-spec rule**: `verify-pack-contents.spec.mjs` unit-tests only the exported pure
helpers (`findMapEntries`, `findMissingRequired`, `resolveSafePath`, `findTrailerHits`,
`isTrailerCandidate`, `summarize`, `WORKSPACES`) against fake listings and a fake file reader — it never shells
out to `npm pack`. This is required, not incidental: `npm run test:gates` runs inside
`version-gate`'s "Source hygiene" step with NO prior build step, so a spec under
`scripts/__test__/*.spec.mjs` that depends on `dist/` or a built package would fail there
even though the real code is fine. An earlier draft of this spec included a real-tree
integration block; it was removed for exactly this reason. Rule for future gates: any
spec picked up by `test:gates` must be buildless; a check that needs built artifacts
belongs in a built CI job (here, `ci.yml`'s `js` job), never in `test:gates`.

### WASM size limit (KB-INV-4, KB-AP-11)

Two steps set `WASM_SIZE_LIMIT` and fail when a raw `mds_wasm_bg.wasm` is larger:
`Report WASM binary sizes` in the `ci.yml` job `WASM — build & test` (it checks
`crates/mds-wasm/pkg` and `pkg-web`), and `Assert WASM binary size limit` in
`publish-npm` (it checks `packages/mds-wasm/dist/node` and `dist/web` before any npm
upload). `scripts/__test__/wasm-build-parity.spec.mjs` requires one `WASM_SIZE_LIMIT=`
line in each file, the same value in both, and a `-gt "$WASM_SIZE_LIMIT"` comparison.
The value is 1,121,000 B on 2026-12-12 (raised in PR #582, OKF knowledge pages, #567:
its CI size of 1,110,909 B plus 10,000 B); read the current value in `ci.yml`.
The headroom with PR #582 is 10,091 B, below the design margin of 18,851 B.

Every WASM release build compiles `mds-core` with `opt-level=2`
(`--config profile.release.package.mds-core.opt-level=2`, next to `codegen-units=1`).
The sites are the `ci.yml` WASM and JS jobs, the `build` script of
`packages/mds-wasm/package.json` (which `publish-npm` runs) and `scripts/build-wasm.sh`.
`scripts/__test__/wasm-build-parity.spec.mjs` requires the option at each site.
Native builds (CLI, napi, Python) do not use it.

The "WHY THIS LIMIT EXISTS" comment in the `ci.yml` step is the rule for a change:

- The limit catches growth that no change asked for: a lost codegen setting, toolchain
  or wasm-bindgen drift with no source change, or a new dependency path. It is not a
  feature budget.
- A new limit is the CI size of the PR plus a margin, rounded up to the next 1,000 B.
  The margin was 30,000 B up to PR #542. The PR #582 raise used 10,000 B, by founder
  decision. The comment above `WASM_SIZE_LIMIT` in `ci.yml` states the current basis.
  If a PR leaves less than the design margin in that comment, state its size cost in
  the PR body.
- Raise the limit only in a separate PR, with an entry in the size ledger of that step.
  The founder can approve a raise inside the feature PR; PR #582 is the one case.
- Use only CI-measured sizes. The local wasm-opt, Binaryen and rustc are not the CI
  versions, so a local size is not the number that CI enforces.

## Constraints

- `cancel-in-progress: false` is non-negotiable; `true` would produce a cancelled run that
  reads as non-failing under `--admin` merge while leaving registries in a partial state (KB-INV-1).
- `publish-testpypi` is intentionally NOT in `publish-crates`'s `needs:` — a TestPyPI failure
  should not abort the live release.
- The 2026-08 fixture `scripts/__test__/fixtures/protection-main.json` holds 6 contexts (15
  live in 2026-09, 16 after Wave 1) — kept byte-identical as a historical baseline. The 2026-09 fixtures added:
  `checks-pr366-e02bcf2.json` (check-runs with suite ids), `runs-pr366-e02bcf2.json`
  (workflow runs mapping suite ids to workflow files), and
  `protection-main-2026-09.json` (15 contexts — the shape before Wave 1's 16th; also kept
  as-is when protection changes, like the 2026-08 baseline).
- The `startup-race-probe` Cargo feature (`mds-cli`) must never ship enabled.
- `debug-panics` Cargo feature must never ship enabled (all three binding crates).

## Anti-Patterns

- **KB-AP-1 — Job-level `if:` to skip PR-inapplicable behaviour**: produces `skipped` under a name the
  verifier does not allow, hard-failing the mandatory pre-merge check on the very PR that adds
  the trigger. Use step-level guards instead.
- **Reformatting `needs:` from inline array to block list**: `extractNeeds` in the spec parser
  reads INLINE arrays only; a block list breaks the spec.
- **KB-AP-2 — Adding a `startsWith(ref, 'refs/tags/v')` guard without adding the job name to
  `TIER_B_EXPECTED_SKIPPED`**: that job's `skipped` conclusion will hard-fail the verifier on
  every branch dry-run.
- **KB-INV-3 — Adding a `ci.yml` job without updating branch protection**: the new job is decorative —
  it can never block a merge.
- **PATCHing a required context in before the job exists on `main`, then letting the merge
  slip**: every open PR — Dependabot's included — runs the old `ci.yml`, never reports the
  new context, and is blocked. Roll back from the saved JSON; after the merge, open PRs need
  a rebase onto the new `main`.
- **KB-AP-12 — Using the whole-protection `PUT .../branches/main/protection`**: it resets every field
  not sent (the pull-request review rules included). Use the scoped
  `PATCH .../protection/required_status_checks`; it leaves `enforce_admins` (must stay
  `false`) untouched.
- **Using `section.includes('refs/tags/v')` in specs to detect a job's guard**: the `# ====`
  banner comment above `publish-crates` contains `startsWith(github.ref, 'refs/tags/v')` and
  lands inside the preceding job's section when `extractJobSection` runs. Use `extractJobIf`
  (4-space `    if:` only) to read job-level guards.
- **KB-AP-4 — SHA-pinning `pypa/gh-action-pypi-publish`**: this is a Docker-trampoline action; GHCR
  holds no image for annotated tag object SHAs. Use a `vX.Y.Z` release tag.
- **Dispatching a dry run before that ref's `ci.yml` finishes**: the CI-history gate in
  `version-gate` fails closed on an in-progress or absent run.
- **KB-AP-5 — Dropping `with: key:` from a matrix job's rust-cache step**: without a per-leg key all
  legs on the same runner OS restore each other's `target/<triple>/` artifacts and
  host-built build scripts. Confirmed live in run 34065573775: every Linux leg in
  `build-napi` restored `v0-rust-build-napi-Linux-x64-6ff13d87-4c33221b`. Spec S20 in
  `release-auth-probe.spec.mjs` fails `Version gate` if a key is removed (#347, #352).
- **Using `job-level container:` on an arm64 runner for Alpine load tests**: GitHub-hosted
  arm64 runners reject `container:` at job level with "JavaScript Actions in Alpine
  containers are only supported on x64 Linux runners". Use `docker run` from a host job
  instead.
- **KB-AP-3 — Adding a `needs:` edge to `publish-crates` without a matching `result == 'success'`
  conjunct in its `if:`**: the `!cancelled()` opener removes the implicit
  success-of-needs gate, so a failed load-test job would not block crates.io publish;
  both `needs:` AND `if:` must name the dependency.
- **Counting `positive control` occurrences without `stripCommentLines` first**: the
  `build-python` banner comment contains the phrase `positive control`; stripping comment
  lines before counting is required to get the correct count.
- **KB-AP-13 — Building a load-test fixture from the crate directory or the artifact root**: `napi
  artifacts --output-dir .` writes every `.node` into the crate root; the artifact also carries
  root-level `*.node` files — either source activates candidate 2 of the loader (`.node`
  beside `index.js`) and short-circuits the fixture, making the test vacuous.
- **KB-AP-13 — Testing the musl addon through `@mdscript/mds`**: its WASM fallback makes the test
  vacuous — a successful load does not prove the native addon was reached.
- **KB-AP-7 — Installing a pinned cargo binary (e.g. cargo-zigbuild) AFTER `Swatinem/rust-cache`**:
  rust-cache deletes every pre-existing `~/.cargo/bin` binary before saving; on a warm cache
  hit it restores nothing to `~/.cargo/bin`, so a binary installed after the step is wiped.
  Place `taiki-e/install-action` with `fallback: none` BEFORE `Swatinem/rust-cache`.
- **KB-AP-6 — Setting any musl linker export (`CARGO_TARGET_*_MUSL_LINKER`)**: cargo-zigbuild's
  `add_env_if_missing` yields to a pre-set `CARGO_TARGET_*_LINKER` value; a leftover export
  from an old wrapper step silently reverts the migration with every gate green. The no-op
  detector step reads both musl linker vars inside `[ -z "${...:-}" ]` guards before the build.
- **Caching `~/.cache/cargo-zigbuild`**: the wrapper cache is version-keyed
  (`~/.cache/cargo-zigbuild/<version>/…`); presence after the build proves cargo-zigbuild
  0.23.0 ran in THAT job. Caching it would allow a prior version's wrappers to persist through
  an upgrade, defeating the version assertion.
- **KB-AP-9 — Changing the napi exports without the probe list**: the PR CI can pass, but
  both Alpine load tests then fail at step 6 of `musl-load-probe.cjs`, and `publish-crates`
  does not start. The `Alpine load probe` test in the napi suite catches the gap first.
- **KB-AP-10 — Changing the manylinux image of the aarch64 glibc leg**: a newer image can
  define `__ARM_ARCH`, but the published wheel tag changes with it. Keep the image and the
  target-scoped `CFLAGS_aarch64_unknown_linux_gnu`.
- **KB-AP-11 — Judging the WASM size from a local build**: the local toolchain and
  wasm-opt are not the CI versions, so the local number is not the one that CI enforces.
  Read the size that the CI step prints in its `::notice::` line.

## Gotchas

- **napi's cargo-zigbuild detector is presence-only**: `@napi-rs/cli` checks for zigbuild with
  `cargo help zigbuild`; if absent it runs an UNPINNED `cargo install cargo-zigbuild` mid-build,
  silently replacing the pinned version. Pre-install with `taiki-e/install-action` and `fallback:
  none` (never `fallback: cargo-binstall`), then assert with `cargo-zigbuild --version` AFTER
  rust-cache and AGAIN after the build. `cargo help zigbuild` is itself non-vacuous — it exits
  101 when the binary is absent and 0 when it is present (verified locally).
- **`cargo zigbuild --version` is NOT a version probe — it exits 2**: cargo-zigbuild's clap enum
  (`src/bin/cargo-zigbuild.rs`) puts `version` on the top-level command and never sets
  `propagate_version`, and neither `cargo_options::Build` nor `CommonOptions` defines a
  `--version` arg, so `cargo zigbuild --version` (and `-V`) fail with `error: unexpected
  argument '--version' found`. Under `set -euo pipefail` that aborts the asserting step and
  fails BOTH musl legs on every tag push, dispatch and release-surface PR. Always probe the
  binary: `cargo-zigbuild --version` prints exactly `cargo-zigbuild 0.23.0`. S22 asserts the
  binary form and rejects the substring `cargo zigbuild --version` anywhere in `build-napi`.
- **`-x` cannot be combined with `--use-napi-cross`**: they are mutually exclusive flags in
  `@napi-rs/cli`; combining them is a build error.
- **`add_env_if_missing` in cargo-zigbuild yields to a pre-set `CARGO_TARGET_*_LINKER`**:
  any lingering musl linker export (from a prior step or a cached `$GITHUB_ENV` restore)
  silently overrides zigbuild's own linker selection. The no-op detector asserts both musl
  linker vars are unset before the build, and S22 rejects any SET form anywhere in the file.
- **Version-keyed wrapper cache (`~/.cache/cargo-zigbuild/0.23.0/…`) is fresh per upgrade**:
  the path includes the version; an upgrade to 0.23.1 gets a new empty directory. The post-build
  step checks `~/.cache/cargo-zigbuild/0.23.0/` to prove the CURRENT version ran (not a cached
  older one). Never include `~/.cache/cargo-zigbuild` in `Swatinem/rust-cache`'s `cache-directories`.
- **RELEASE_SURFACE set-equality is spec-enforced**: `RELEASE_SURFACE` in
  `verify-pr-checks.mjs` and `on.pull_request.paths:` in `release.yml` must be identical sets.
  Spec S10 in `release-auth-probe.spec.mjs` asserts this. If you add a path to one, add it
  to the other.
- **Positive controls must be exercised via a draft PR, not a bare branch dispatch**: a bare
  branch has no `ci.yml` run; a dispatch from it fails at the CI-history gate before the
  rehearsal job runs.
- **`npm run test:gates` runs inside `version-gate`**: pin-policy violations (S16: must match
  `^v\d+\.\d+\.\d+$`) fail `Version gate` before `rehearse-publish-python` ever starts.
  Observed in run 34064235589 (commit-sha pin → Version gate failed, rehearsal skipped).
- **`extractJobSection` in the spec parser runs from `  <id>:` to the next 2-space job id**:
  any banner comment above a job (e.g. the `# ====` separator above `publish-crates`)
  belongs to the PRECEDING job's section, not to `publish-crates`. Assert guards via
  `extractJobIf`, never `section.includes()`.
- **Release-surface Dependabot and fork PRs fail `Version gate`**. Each new
  `rust-cache` release or move of the Rust toolchain action's stable branch can
  open such a PR. Replace it with a maintainer PR. Verify the upstream revision
  and update all sites that use that pin. `Credential probe` reports a notice on
  PR runs. Run the branch dry run after CI passes to check the registries.
- **TestPyPI pending publisher expires ~30 days after creation** if no upload lands. A missing
  or expired record causes `Trusted publishing exchange failure: invalid-publisher` in
  `publish-testpypi`.
- **`docker pull` in Gate 3/4 is bounded to 3 attempts**: a transient GHCR outage can cause
  the rehearsal to fail; `gh run rerun <id> --failed` is the recovery path, not a code change.
- **A second dispatch on the same ref queues behind the first** (concurrency group
  `release-${{ github.ref }}`); it does not cancel it.
- **`version-gate` prints a `::notice::` not a `::skip::`** when it skips the CI-history step
  on `pull_request`: the job still completes `success`, which is the required state.
- **rust-cache cache scope**: `pull_request` caches live under `refs/pull/N/merge` and are
  invisible to a `workflow_dispatch` on the branch. `main` has no `release.yml` caches
  (the workflow never runs on push-to-main), so tag runs are always cold. Warm-cache
  evidence comes from a second dispatch on the same branch ref (or a PR-run rerun) —
  never from a dispatch that follows a PR run.
- **crates.io token — no read-only probe**: `GET /api/v1/me` is `AuthCheck::only_cookie()`
  and returns HTTP 403 for any API token. The only token-accepting read route
  (`GET /api/v1/me/tokens/{id}`) rejects scoped tokens with HTTP 403. The non-empty guard
  in `credential-probe` is therefore the strongest check available. A revoked token is first
  detected at `cargo publish` (fail-before-write, after the build matrix is paid for). The
  release stays re-runnable on the same tag: see the v0.4.0 precedent (`gh run rerun --failed`). Durable fix tracked in #368.
- **`napi-staged` artifact carries root-level `*.node` files** in addition to `npm/**`: the
  artifact upload captures the crate root, which may contain multiple addon vintages from
  prior `build:native` or `napi build --platform` calls. Never place a `.node` file beside
  `index.js` in a load-test fixture — loader candidate 2 would short-circuit and bypass
  the platform-package lookup.
- **`extractNeeds` is comment-stripped**: the parser strips comment lines from the job
  section before matching `needs: [...]` so `# needs: [bogus]` is ignored. A comment above
  an inline `needs:` line would previously confuse parsers that did not strip first.
- **`/usr/bin/ldd` on `node:22-alpine` is musl-utils' script**: the file is a shell script
  containing the literal string `musl`; `readFileSync('/usr/bin/ldd', 'utf-8').includes('musl')`
  is the `isMusl()` predicate both in `index.js` and in `musl-load-probe.cjs`.
- **Docker Hub pull limit exemption for hosted runners**: GitHub-hosted runners are exempt
  from Docker Hub's anonymous pull limit for public images (documented at
  docs.github.com/en/actions/reference/limits). A mirror (`public.ecr.aws`) would operate
  under a tighter tier. The gate uses Docker Hub directly and is blocking.
- **Alpine container runs with `-w /w`**: `node:22-alpine` sets no `WORKDIR`, so the default
  container cwd is `/`. This gate's first run (PR #370) surfaced #371 — mds-core failed every
  string compile whose base directory was a filesystem root with "cannot resolve path /: file
  not found: /". #371 is fixed (`NativeFs::canonical_dir`); the flag stays as a regression
  tripwire. All four `docker run` invocations in the Alpine load-test steps pass `-w /w`,
  `musl-load-probe.cjs` asserts `process.cwd() === '/w'` so a dropped flag fails loudly, and
  S21 pins `-w /w` in the needle list.
- **`DEBUG` env on `Build addon` was deliberately NOT added**: there is no verified `@napi-rs/cli`
  debug namespace to enable, and the wrapper-cache presence check (wrappers found under
  `~/.cache/cargo-zigbuild/0.23.0/wrappers/` by the post-build step) is the run-proof that
  cargo-zigbuild 0.23.0 actually executed in the job.
- **`NPM_TOKEN` has a lifetime of about 60 days**. The 2026-09-24 rotation put
  the next due date near 2026-11-20. Run the branch dry run before the tag push.
  `Credential probe` skips `npm whoami` on PR runs. If npm uses OIDC trusted
  publishing, this manual rotation is not necessary.
- **Dependabot may retarget a superseded PR instead of closing it**: when a newer
  Dependabot PR supersedes an older one for the same dependency, Dependabot can rebase
  the OLD PR onto the new target rather than closing it, leaving its title and branch
  name stale (observed with a stale PR during the 2026-09-24 dependency sweep, PRs
  #398–#402). Adopt the version to bump from the PR's diff, not its title or branch
  name, and close the superseded PR by hand once you've confirmed which one actually
  merged.
- **The local twin of `rust-windows` does not cover `mds-cli`**: a CI step with no local
  counterpart cannot be checked locally. The closest local check is a cross-compiled
  `cargo clippy -p mds-core --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
  (the same command as CLAUDE.md). `mds-cli` builds `mds-fetch`, and the ring C build
  needs the MSVC headers, so only the CI job covers `mds-cli`. A clean local cross-clippy
  is necessary, not sufficient: it cannot catch a test that fails at runtime.

## Key Files

- `.github/workflows/release.yml` — the twelve-job release workflow.
- `.github/workflows/ci.yml` — the build and test workflow. Its contexts populate Tier A.
- `scripts/release-manifest.mjs` — the workspace members that the version scripts check.
- `scripts/verify-versions.mjs` — the version check for release manifests and both lockfiles.
- `scripts/bump-version.mjs` — the version update for release manifests and both lockfiles.
- `scripts/__test__/action-pins.spec.mjs` — the action pin and Rust toolchain input checks.
- `scripts/verify-pr-checks.mjs` — mandatory pre-merge verifier; exports `EXPECTED_CONTEXTS`,
  `TIER_B_EXPECTED_SKIPPED`, `RELEASE_SURFACE`, `RELEASE_SURFACE_CONTEXTS`.
- `scripts/musl-load-probe.cjs` — Alpine container smoke-test for musl napi addons; accepts
  `linux-x64-musl` or `linux-arm64-musl` as argv[2]; run inside `node:22-alpine` via
  `docker run --rm --network none --pull=never -w /w -v <staged-dir>:/w:ro <image> node /w/probe.cjs <platform>`.
  Step 6 holds `EXPECTED_EXPORTS`, the exact addon export list.
- `crates/mds-napi/__test__/index.spec.mjs` — its `Alpine load probe` test pins `EXPECTED_EXPORTS` to the built addon.
- `scripts/__test__/wasm-build-parity.spec.mjs` — requires the same `WASM_SIZE_LIMIT` in `ci.yml` and `release.yml`.
- `scripts/verify-pack-contents.mjs` — reject dangling source maps and require WASM license files (#136).
- `scripts/__test__/verify-pack-contents.spec.mjs` — tests for the pack gate's pure helpers.
- `scripts/__test__/notice.spec.mjs` — tests for NOTICE content, package settings, and release checks (#136).
- `tsconfig.base.json` — `sourceMap`/`declarationMap` both `false`; all six TS packages
  inherit this, which is why the pack-contents gate can assert their absence globally.
- `scripts/__test__/verify-pr-checks.spec.mjs` — specs for the verifier (M10c, S13, S18 rules;
  length assertion for `EXPECTED_CONTEXTS`).
- `scripts/__test__/release-auth-probe.spec.mjs` — specs for release.yml structure: pin shape
  (S16), pin floor v1.14.3 (S23), set equality S10, guard detection, no `${{ }}` literal (S19), `uses:` count
  (S14), per-leg cache key (S20), cargo token -z guard (S3 extension), Alpine load test
  job structure and wiring (S21), cargo-zigbuild musl build: `-x` flag, install-before-cache
  ordering, `fallback: none`, no musl linker exports, no-op detector, post-build wrapper
  assert, readelf ALLOWED_NEEDED literal, setup-zig SHA pin (S22).
- `scripts/__test__/fixtures/protection-main.json` — 6-context branch protection (historical,
  2026-08 baseline; kept byte-identical).
- `scripts/__test__/fixtures/protection-main-2026-09.json` — 15-context branch protection
  (2026-09, before the 16th context; historical once Wave 1 merges).
- `scripts/__test__/fixtures/checks-pr366-e02bcf2.json` — check-runs with suite ids (2026-09).
- `scripts/__test__/fixtures/runs-pr366-e02bcf2.json` — workflow runs mapping suite ids to
  workflow files (2026-09).
- `RELEASING.md` — full release runbook including pre-flight checklist, tag-push procedure,
  and post-release verification.

## Related

- `.devflow/features/mds-napi/KNOWLEDGE.md` — the napi addon API surface; its exports feed
  the probe list of KB-AP-9.
- `.devflow/features/mds-compiler/KNOWLEDGE.md` — covers `crates/mds-fetch/`, the source
  of the ring dependency in the wheel and Windows builds.
- `RELEASING.md` — "Branch protection" and "Adding a required CI context" runbooks, and
  the partial-release recovery table.
- `CLAUDE.md` — the local cross-clippy command for the Windows target.
