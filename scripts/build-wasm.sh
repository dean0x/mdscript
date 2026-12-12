#!/bin/bash
set -euo pipefail
if ! node "$(dirname -- "${BASH_SOURCE[0]}")/check-wasm-tools.mjs"; then
  printf '%s\n' 'WASM tool drift warning: could not run the Node check' >&2
fi
# Use the same WASM release profile options as CI and the npm build.
wasm-pack build crates/mds-wasm --target nodejs --out-dir pkg -- --config profile.release.codegen-units=1 --config profile.release.package.mds-core.opt-level=2
wasm-pack build crates/mds-wasm --target web --out-dir pkg-web -- --config profile.release.codegen-units=1 --config profile.release.package.mds-core.opt-level=2
