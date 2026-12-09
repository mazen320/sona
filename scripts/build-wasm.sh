#!/usr/bin/env bash
set -euo pipefail
cargo build -p sona-wasm --target wasm32-unknown-unknown --release
mkdir -p web
cp target/wasm32-unknown-unknown/release/sona_wasm.wasm web/sona.wasm
ls -lh web/sona.wasm
