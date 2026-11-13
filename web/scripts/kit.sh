#!/bin/sh
# Builds the shared Rust kit (crates/kit) to WebAssembly for the client, into
# src/kit/wasm. Needs the wasm32-unknown-unknown target and the wasm-bindgen
# CLI at the version crates/kit pins; binaryen's wasm-opt ($WASM_OPT, else on
# PATH) shrinks it further when present.
set -eu
web=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$web/.." && pwd)
want=$(sed -n 's/^wasm-bindgen = { version = "=\([^"]*\)".*/\1/p' "$root/crates/kit/Cargo.toml")
have=$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2 || true)
if [ "$have" != "$want" ]; then
  echo "kit: wasm-bindgen $want is needed, found ${have:-none}: cargo install wasm-bindgen-cli --version $want --locked" >&2
  exit 1
fi
target=${CARGO_TARGET_DIR:-$root/target}
built="$target/wasm32-unknown-unknown/wasm/muxscope_kit.wasm"
out="$web/src/kit/wasm"
before=$(stat -c %Y "$built" 2>/dev/null || echo 0)
cargo rustc --quiet --manifest-path "$root/Cargo.toml" -p muxscope-kit --lib --crate-type cdylib \
  --features wasm --target wasm32-unknown-unknown --profile wasm --locked
# Nothing changed: keep what was generated, so watchers do not reload.
[ -e "$out/kit_bg.wasm" ] && [ "$(stat -c %Y "$built")" = "$before" ] && exit 0
wasm-bindgen --target web --out-dir "$out" --out-name kit "$built"
opt=${WASM_OPT:-wasm-opt}
if command -v "$opt" > /dev/null 2>&1; then
  "$opt" -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --strip-debug --strip-producers "$out/kit_bg.wasm" -o "$out/kit_bg.wasm"
fi
