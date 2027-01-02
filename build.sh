#!/bin/bash
# Builds appcheck to bin/appcheck, one file that runs on any 64-bit Linux, or on Windows (in Git Bash) to bin/appcheck.exe.
# `build.sh test` runs its tests instead. Needs Rust with the target below: cargo on PATH, or the folder in RUST_HOME.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
case "$(uname -s)" in MINGW* | MSYS*) target=x86_64-pc-windows-msvc exe=.exe tmp=/tmp ;; *) target=x86_64-unknown-linux-musl exe= tmp=/var/tmp ;; esac
for r in "${RUST_HOME:-}" /BigData/fleet/tools/rust; do [ -n "$r" ] && [ -x "$r/bin/cargo" ] && { PATH=$r/bin:$PATH; break; }; done
work=$(mktemp -d "${TMPDIR:-$tmp}/appcheck.XXXXXX"); trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR=$work CARGO_HOME=$work/home CARGO_BUILD_TARGET=$target # not ~/.cargo: a rustup there would bring its own compiler
if [ "${1:-}" = test ]; then cargo test --locked --quiet && cargo clippy --locked --quiet --all-targets -- -D warnings; exit; fi
cargo build --release --locked --quiet
mkdir -p bin && install -m 755 "$work/$target/release/appcheck$exe" "bin/appcheck.new$exe" && mv -T "bin/appcheck.new$exe" "bin/appcheck$exe"
echo "built bin/appcheck$exe"
if [ -n "$exe" ]; then cargo build --release --locked --quiet --example instant-window && install -m 755 "$work/$target/release/examples/instant-window.exe" bin/; fi
