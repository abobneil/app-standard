#!/bin/bash
# Builds appcheck to bin/appcheck, one file that runs on any x86-64 Linux. `build.sh test` runs its tests instead.
# Needs Rust with the x86_64-unknown-linux-musl target: cargo on PATH, or the folder in RUST_HOME.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
for r in "${RUST_HOME:-}" /BigData/fleet/tools/rust; do [ -n "$r" ] && [ -x "$r/bin/cargo" ] && { PATH=$r/bin:$PATH; break; }; done
work=$(mktemp -d "${TMPDIR:-/var/tmp}/appcheck.XXXXXX"); trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR=$work CARGO_HOME=$work/home # not ~/.cargo: a rustup there would bring its own compiler
if [ "${1:-}" = test ]; then cargo test --locked --quiet && cargo clippy --locked --quiet -- -D warnings; exit; fi
cargo build --release --locked --quiet
mkdir -p bin && install -m 755 "$work/x86_64-unknown-linux-musl/release/appcheck" bin/appcheck.new && mv -T bin/appcheck.new bin/appcheck
echo "built bin/appcheck"
