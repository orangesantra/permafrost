#!/usr/bin/env bash
# Gate G3: Winternitz vault signing in the browser.
#
# Compiles the signer to wasm32, signs a VaultAction in node, and requires the
# result to be byte-identical to the native signer -- then verifies the
# WASM-produced signature natively.
#
# Usage: ./gates/g3-wasm/run.sh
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

echo "building native signer..."
cargo build --quiet --manifest-path rust/Cargo.toml --bin g3-native
echo "building wasm signer..."
(cd rust && wasm-pack build --target nodejs --out-dir ../js/pkg --out-name g3 2>&1 | grep -E '^\[(ERR|WARN)|error' || true)

./rust/target/debug/g3-native export > "$OUT/native.json"
node js/g3.mjs "$OUT/native.json" "$OUT/wasm.json"

field() { python3 -c "import json,sys;print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$OUT/wasm.json" "$1"; }
VK=$(field verifying_key); DG=$(field digest); SG=$(field signature)

fail=0
echo
got=$(./rust/target/debug/g3-native verify "$VK" "$DG" "$SG")
if [ "$got" = VALID ]; then echo "  PASS  native verifies the wasm signature"; else echo "  FAIL  native verify — got '$got'"; fail=1; fi

BAD="${SG:0:2}$(printf '%02x' $(( 0x${SG:2:2} ^ 0x01 )) )${SG:4}"
got=$(./rust/target/debug/g3-native verify "$VK" "$DG" "$BAD")
case "$got" in INVALID*) echo "  PASS  native rejects a tampered wasm signature";; *) echo "  FAIL  tamper check — got '$got'"; fail=1;; esac

got=$(./rust/target/debug/g3-native verify "$VK" "${DG:0:2}ff${DG:4}" "$SG")
case "$got" in INVALID*) echo "  PASS  native rejects a different digest";; *) echo "  FAIL  digest check — got '$got'"; fail=1;; esac

echo
if [ "$fail" -eq 0 ]; then echo "G3 PASSED"; else echo "G3 FAILED"; exit 1; fi
