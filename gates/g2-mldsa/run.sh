#!/usr/bin/env bash
# Gate G2: ML-DSA-65 interop between Rust (`ml-dsa`) and the browser
# (@noble/post-quantum). Rust emits vectors, JS checks them, then Rust verifies
# JS's own signatures so both directions are covered.
#
# Usage: ./gates/g2-mldsa/run.sh
set -euo pipefail
cd "$(dirname "$0")"
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT

echo "building rust side..."
cargo build --quiet --manifest-path rust/Cargo.toml

[ -d js/node_modules ] || (echo "installing js deps..."; npm --prefix js ci --silent)

./rust/target/debug/g2-mldsa export > "$OUT/vectors.json"
node js/g2.mjs "$OUT/vectors.json" "$OUT/js-vectors.json"

# Reverse direction: Rust must accept what noble produced, in both modes.
read_field() { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$OUT/js-vectors.json" "$1"; }
PK=$(read_field pk); MSG=$(read_field msg)
SD=$(read_field sig_deterministic); SH=$(read_field sig_hedged)

fail=0
expect() { # expect <label> <expected> <actual>
  if [ "$3" = "$2" ]; then echo "  PASS  $1"; else echo "  FAIL  $1 — got '$3'"; fail=1; fi
}
echo
expect "T8 rust verifies noble deterministic signature" VALID "$(./rust/target/debug/g2-mldsa verify "$PK" "$MSG" "$SD")"
expect "T9 rust verifies noble hedged signature"        VALID "$(./rust/target/debug/g2-mldsa verify "$PK" "$MSG" "$SH")"
TAMPERED="${SH:0:2}ff${SH:4}"
got=$(./rust/target/debug/g2-mldsa verify "$PK" "$MSG" "$TAMPERED")
case "$got" in INVALID*) echo "  PASS  T10 rust rejects a tampered noble signature";; *) echo "  FAIL  T10 — got '$got'"; fail=1;; esac

echo
if [ "$fail" -eq 0 ]; then echo "G2 PASSED"; else echo "G2 FAILED"; exit 1; fi
