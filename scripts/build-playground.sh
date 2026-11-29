#!/usr/bin/env bash
# Builds the playground (oxeon.dev/play/) into website/play/: the game and
# the language server as WebAssembly, and the page around them. Needs the
# wasm32-unknown-unknown target, wasm-bindgen (the version in
# playground/Cargo.lock), wasm-opt, and Node.js.
set -euo pipefail
cd "$(dirname "$0")/../playground"

wasm_bindgen=${WASM_BINDGEN:-wasm-bindgen}
want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
have=$("$wasm_bindgen" --version | awk '{print $2}')
if [ "$want" != "$have" ]; then
  echo "wasm-bindgen $have doesn't match the crate's $want: cargo install wasm-bindgen-cli --version $want (or set WASM_BINDGEN)" >&2
  exit 1
fi

cargo build --locked --target wasm32-unknown-unknown --profile web -p oxeon-playground -p oxeon-playground-lsp
rm -rf dist
for crate in oxeon_playground oxeon_playground_lsp; do
  "$wasm_bindgen" --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir dist "target/wasm32-unknown-unknown/web/$crate.wasm"
  wasm-opt -Oz --all-features "dist/${crate}_bg.wasm" -o "dist/${crate}_bg.wasm"
done

cd web
npm ci --no-audit --no-fund
node build.mjs
