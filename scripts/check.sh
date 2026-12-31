#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"

step() {
  printf '\n== %s ==\n' "$1"
}

step "cargo test --workspace"
cargo test --workspace

step "cargo bench -p optic-core"
cargo bench -p optic-core

step "release host + FFI + PE network-import gate"
cargo build --release -p optic-host -p optic-ffi
cargo test -p opticbus-audit

if [ -f target/release/optic-host.exe ]; then
  step "host selftest"
  ./target/release/optic-host.exe --selftest
fi

if [ -f target/debug/optic-parallax-demo.exe ] || [ -f target/debug/optic-parallax-demo ]; then
  step "demo selftest"
  cargo build -q -p optic-parallax-demo
  if [ -f target/debug/optic-parallax-demo.exe ]; then
    ./target/debug/optic-parallax-demo.exe --selftest
  else
    ./target/debug/optic-parallax-demo --selftest
  fi
fi

step "gaze-calibrate selftest"
cargo build -q -p optic-gaze-calibrate
if [ -f target/debug/optic-gaze-calibrate.exe ]; then
  ./target/debug/optic-gaze-calibrate.exe --selftest
else
  ./target/debug/optic-gaze-calibrate --selftest
fi

step "All checks passed"
