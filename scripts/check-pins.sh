#!/usr/bin/env bash
# Guard the dependency pins that keep the build working.
#
# anchor-lang 1.2.2 and litesvm 0.15 share a graph built on wincode 0.5.x.
# Three crates jumped to wincode 0.6.x in later releases. If any of them drifts
# up, `solana-system-interface` receives an `Address` whose wincode traits come
# from the other version, and the IDL build dies with ~28 confusing
# "trait bound `Address: SchemaRead` is not satisfied" errors after a full
# compile. A plain `cargo update` is enough to cause it.
#
# Run this before trusting a build, and after touching dependencies.
set -euo pipefail
cd "$(dirname "$0")/.."

fail=0
check() {
  local name=$1 want=$2
  local got
  got=$(grep -A1 "^name = \"$name\"$" Cargo.lock | grep '^version' | sed 's/version = "//;s/"//' | tr '\n' ' ')
  if [[ "$got" != *"$want"* ]]; then
    echo "  FAIL $name: expected $want, lock has: $got"
    fail=1
  else
    echo "  ok   $name $want"
  fi
}

echo "Checking dependency pins..."
check solana-address     2.6.1
check solana-instruction 3.4.0
check solana-pubkey      4.2.0

# Only solana-bls-signatures may use wincode 0.6.x; it does not exchange
# Address types with solana-system-interface.
offenders=$(python3 - <<'PY'
import re
s = open('Cargo.lock').read()
bad = []
for b in s.split('[[package]]'):
    nm = re.search(r'name = "([^"]+)"', b)
    if not nm:
        continue
    if re.search(r'"wincode 0\.6', b) and nm.group(1) != 'solana-bls-signatures':
        bad.append(nm.group(1))
print(' '.join(sorted(set(bad))))
PY
)
if [[ -n "$offenders" ]]; then
  echo "  FAIL unexpected crates on wincode 0.6.x: $offenders"
  fail=1
else
  echo "  ok   wincode 0.6.x confined to solana-bls-signatures"
fi

if [[ $fail -ne 0 ]]; then
  cat <<'MSG'

Pins have drifted. Restore them with:

  cargo update -p solana-instruction@<current> --precise 3.4.0
  cargo update -p solana-pubkey@<current>      --precise 4.2.0
  cargo update -p solana-address@<current>     --precise 2.6.1

Run them in that order; each one unblocks the next.
MSG
  exit 1
fi
echo "All pins OK."
