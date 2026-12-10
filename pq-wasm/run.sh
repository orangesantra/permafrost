#!/usr/bin/env bash
# Gate: does the shipped browser package behave exactly like native Rust?
#
# `gates/g3-wasm` answered this for one function as a feasibility check. This is
# the same test for the package the app actually imports, across every
# deterministic export.
#
# Byte-identical is the bar, not "both verify". The digest runs through
# Keccak-256, which `solana-keccak-hasher` implements with the `sol_keccak256`
# syscall on SBF and the `sha3` crate elsewhere; only comparing bytes proves the
# browser and the publisher agree. Both sides call the same `parity_report()`,
# so this diffs one implementation across two compilers rather than two
# harnesses that could drift.
#
# Usage: ./pq-wasm/run.sh
set -euo pipefail
cd "$(dirname "$0")"
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT

command -v wasm-pack >/dev/null 2>&1 || export PATH="$HOME/.local/bin:$PATH"
if ! command -v wasm-pack >/dev/null 2>&1; then
  echo "wasm-pack not found. Install it with:" >&2
  echo "  curl -sSL https://github.com/rustwasm/wasm-pack/releases/download/v0.13.1/wasm-pack-v0.13.1-x86_64-unknown-linux-musl.tar.gz | tar xz --strip-components=1 -C ~/.local/bin --wildcards '*/wasm-pack'" >&2
  exit 1
fi
rustup target list --installed | grep -qx wasm32-unknown-unknown \
  || rustup target add wasm32-unknown-unknown

fail=0
pass() { echo "  PASS  $1"; }
bad()  { echo "  FAIL  $1"; fail=1; }

echo "building native (debug)..."
cargo build --quiet --bin pq-wasm-parity
echo "building wasm for the browser -> pkg/ ..."
wasm-pack build --target web --release 2>&1 | grep -E '^\[ERR|error' || true
# The browser needs --target web; node cannot load that glue directly. The wasm
# bytes are identical between the two targets -- only the JS wrapper differs --
# so running the nodejs build is a faithful check of the web one.
echo "building wasm for node (parity only)..."
wasm-pack build --target nodejs --out-dir "$OUT/node-pkg" --out-name pq_wasm --release 2>&1 \
  | grep -E '^\[ERR|error' || true

./target/debug/pq-wasm-parity > "$OUT/native.json"
node -e "
const m = require('$OUT/node-pkg/pq_wasm.js');
// Native uses println!, so match its trailing newline rather than diffing it.
process.stdout.write(m.parity_report() + '\n');
" > "$OUT/wasm.json"

echo
# Comparing a debug native build against a release wasm build on purpose: if an
# optimisation level could change a signature, that is exactly what must fail.
if diff -q "$OUT/native.json" "$OUT/wasm.json" >/dev/null; then
  pass "every deterministic export is byte-identical on wasm32 and native"
else
  bad "wasm32 and native disagree"
  diff "$OUT/native.json" "$OUT/wasm.json" | head -20
fi

field() { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$OUT/wasm.json" "$1"; }
sub()   { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))[sys.argv[2]][sys.argv[3]])" "$OUT/wasm.json" "$1" "$2"; }

[ "$(field verify_own_digest)" = True ] \
  && pass "a signature verifies against its own digest" \
  || bad "signature does not verify"
# A lockdown signature must never authorise a withdrawal: the action byte is
# covered by the signature precisely so this cannot be replayed.
[ "$(field verify_crossed)" = False ] \
  && pass "a lockdown signature is rejected against a withdrawal digest" \
  || bad "lockdown signature verified against the wrong digest"
[ "$(field keccak_of_message)" = "$(sub withdraw digest)" ] \
  && pass "the signed digest is Keccak-256 of the canonical message" \
  || bad "digest is not Keccak of the message"

# Entropy must come from the platform CSPRNG. A stub would hand every user the
# same vault key, and nothing else in this gate would notice.
node -e "
const m = require('$OUT/node-pkg/pq_wasm.js');
const a = m.generate_recovery_phrase(), b = m.generate_recovery_phrase();
if (a === b) { console.error('identical phrases'); process.exit(1); }
if (a.split(' ').length !== 24) { console.error('not 24 words'); process.exit(1); }
if (m.recovery_phrase_to_seed(a) === m.recovery_phrase_to_seed(b)) { console.error('same seed'); process.exit(1); }
" && pass "two generated phrases differ (CSPRNG is real, 24 words)" \
  || bad "recovery phrase generation is not random"

SIZE=$(wc -c < pkg/pq_wasm_bg.wasm)
echo
echo "  pkg/pq_wasm_bg.wasm  $SIZE bytes"
echo "  exports: $(grep -c '^export function' pkg/pq_wasm.js)"
echo
if [ "$fail" -eq 0 ]; then echo "pq-wasm PASSED"; else echo "pq-wasm FAILED"; exit 1; fi
