#!/usr/bin/env bash
# Bring the whole demo up: publisher loop, HTTP API, frontend.
#
# Three processes have to be alive before the pages show anything. The publisher
# loop signs and submits prices; the API serves the ML-DSA attestations the
# chain has no room for, plus the scanner's price proxy; the Next dev server
# serves the pages. Starting them by hand is three terminals and one shared set
# of environment variables, and forgetting one produces a page that looks broken
# rather than one that says what is missing.
#
# Anything already running is reused, not duplicated, and is left running on
# exit. That matters most for the publisher: two loops sharing
# ORACLE_WOTS_SEED_HEX would both sign at the same key position, and two
# signatures from one Winternitz key are enough for anyone to forge a third.
# That is the only unrecoverable mistake in this project, so reuse is not a
# convenience here -- it is the safe branch.
set -euo pipefail
cd "$(dirname "$0")/.."

LOG_DIR=.demo-logs
mkdir -p "$LOG_DIR"

# --- configuration -----------------------------------------------------------

if [[ ! -f .env ]]; then
  echo "No .env here. Copy .env.example to .env and fill it in." >&2
  exit 1
fi

# These are secrets. Load them without tracing, and never echo a value: only
# the names of missing ones are ever printed.
#
# The file wins over the environment, deliberately: what runs is what .env says,
# so a variable left exported in a shell hours ago cannot quietly change which
# chain or which seed this signs with. The knobs that are not in .env --
# API_BIND, WEB_PORT, FEEDS_CONFIG, HEALTH_TIMEOUT_SECS -- are still overridable
# per run.
set -a
# shellcheck disable=SC1091
. ./.env
set +a

missing=()
for name in PROGRAM_ID ORACLE_WOTS_SEED_HEX ORACLE_MLDSA_SEED_HEX COINGECKO_API_KEY; do
  [[ -n "${!name:-}" ]] || missing+=("$name")
done
if (( ${#missing[@]} )); then
  echo "Empty in .env: ${missing[*]}" >&2
  echo "See .env.example for what each one is and how to generate it." >&2
  exit 1
fi

RELAYER_KEYPAIR_PATH="${RELAYER_KEYPAIR_PATH:-./keys/relayer.json}"
if [[ ! -f "$RELAYER_KEYPAIR_PATH" ]]; then
  echo "No relayer keypair at $RELAYER_KEYPAIR_PATH." >&2
  echo "It pays for every publish. See scripts/import-keypair.py." >&2
  exit 1
fi

# Best-effort balance check. The relayer pays for every publish, and an empty
# one fails exactly like a bad CoinGecko key or a rate-limited RPC does: feeds
# simply go stale. Only the public address is ever printed.
if command -v solana-keygen >/dev/null 2>&1 && command -v curl >/dev/null 2>&1; then
  relayer=$(solana-keygen pubkey "$RELAYER_KEYPAIR_PATH" 2>/dev/null || true)
  if [[ -n "$relayer" ]]; then
    lamports=$(curl -fsS --max-time 10 "${SOLANA_RPC_URL:-https://api.devnet.solana.com}" \
      -H 'content-type: application/json' \
      -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"getBalance\",\"params\":[\"$relayer\"]}" \
      2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["result"]["value"])' \
      2>/dev/null || true)
    if [[ -n "$lamports" ]]; then
      # Five feeds a minute at 5000 lamports each is about 0.036 SOL a day.
      if (( lamports < 50000000 )); then
        echo "Relayer $relayer holds $(( lamports / 1000000 )) mSOL -- under a day" >&2
        echo "  of publishing. Top it up: solana airdrop 2 $relayer --url devnet" >&2
      fi
    fi
  fi
fi

API_BIND="${API_BIND:-127.0.0.1:8080}"
API_PORT="${API_BIND##*:}"
API_BASE="http://127.0.0.1:$API_PORT"
WEB_PORT="${WEB_PORT:-3000}"
# Long enough for a cold first pass over every feed, plus one held round if a
# feed's stored price moved more than its deviation limit while nothing ran.
HEALTH_TIMEOUT_SECS="${HEALTH_TIMEOUT_SECS:-240}"

# --- prerequisites the repo does not carry -----------------------------------

if [[ ! -d app/node_modules ]]; then
  echo "Installing frontend dependencies..."
  ( cd app && npm install --silent )
fi

if [[ ! -f app/public/pq/pq_wasm_bg.wasm ]]; then
  echo "Building pq-wasm (gitignored, so a fresh clone always needs this)..."
  ( cd app && npm run --silent wasm )
fi

if [[ ! -f app/.env.local ]]; then
  cp app/.env.local.example app/.env.local
  echo "Created app/.env.local from the example."
  echo "  It points at the public devnet RPC, which rate-limits. Put your own"
  echo "  endpoint in NEXT_PUBLIC_RPC_URL before showing this to anyone."
fi

# --- process management ------------------------------------------------------

started=()

cleanup() {
  # Captured first: the trap must not change the status the script is exiting
  # with. Returning 0 from here would make every failure above look like success.
  local status=$?
  trap - INT TERM EXIT
  (( ${#started[@]} )) || exit "$status"
  echo
  echo "Stopping what this script started..."
  for pid in "${started[@]}"; do
    # Each service runs in its own process group, so the group gets the signal:
    # `npm run dev` spawns next-server as a grandchild, and killing only the
    # npm process would leave the port occupied by an orphan.
    kill -- -"$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
  done
  wait 2>/dev/null || true
  echo "Stopped."
  exit "$status"
}
trap cleanup INT TERM EXIT

listening() {
  if command -v ss >/dev/null 2>&1; then
    ss -ltnH "sport = :$1" 2>/dev/null | grep -q .
  else
    (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null
  fi
}

# True when a dev server for *this* repo's app/ is already running.
#
# Matching on the command name alone catches every project's `next dev`, and
# refusing to start because an unrelated repo is being worked on is wrong: the
# hazard is only a second server sharing *this* app/.next. So the test is the
# process's working directory, not its name.
our_dev_server() {
  local app pid cwd
  app=$(cd app && pwd -P) || return 1
  for pid in $(pgrep -f 'next dev|next-server' 2>/dev/null); do
    cwd=$(readlink -f "/proc/$pid/cwd" 2>/dev/null) || continue
    if [[ "$cwd" == "$app" || "$cwd" == "$app"/* ]]; then
      return 0
    fi
  done
  return 1
}

# start <label> <logfile> <command...>
start() {
  local label=$1 log=$2
  shift 2
  if command -v setsid >/dev/null 2>&1; then
    setsid "$@" >"$log" 2>&1 &
  else
    "$@" >"$log" 2>&1 &
  fi
  local pid=$!
  started+=("$pid")
  echo "  $label: started (pid $pid, log $log)"
}

# --- publisher ---------------------------------------------------------------

echo "Building the publisher..."
cargo build --quiet --manifest-path services/oracle-publisher/Cargo.toml
PUBLISHER=services/oracle-publisher/target/debug/oracle-publisher

# Read-only pre-flight. A feed that does not exist yet produces no attestation
# and no error anyone would recognise -- the pages just stay empty for four
# minutes. `plan` sends nothing and says which feeds are missing, and it fails
# early if the RPC endpoint is wrong, which otherwise looks the same.
echo "Checking the feeds on chain..."
"$PUBLISHER" plan >"$LOG_DIR/plan.log" 2>&1 || true
absent=$(grep -c MISSING "$LOG_DIR/plan.log" || true)
present=$(grep -c EXISTS "$LOG_DIR/plan.log" || true)
if (( absent > 0 )); then
  echo "  $absent feed(s) do not exist yet." >&2
  if (( present == 0 )); then
    echo "  None at all were found, which looks the same whether this is a fresh" >&2
    echo "  ORACLE_WOTS_SEED_HEX or the wrong PROGRAM_ID. Check the program id in" >&2
    echo "  $LOG_DIR/plan.log against the addresses it printed before creating" >&2
    echo "  anything." >&2
  fi
  echo "  A feed's address is derived from its first Winternitz key, so creating" >&2
  echo "  one binds it to ORACLE_WOTS_SEED_HEX forever: lose that seed and the" >&2
  echo "  feed can never be updated again. Back the seed up, then:" >&2
  echo "    $PUBLISHER init-feeds" >&2
  exit 1
fi
if (( present == 0 )); then
  echo "  Could not read a single feed. See $LOG_DIR/plan.log -- this is almost" >&2
  echo "  always SOLANA_RPC_URL or PROGRAM_ID." >&2
  exit 1
fi
echo "  $present feed(s) live."

echo "Starting services..."

# After the publisher has been moved to a host (docs/hosting.md), this script
# is the most likely way to accidentally start a second signing loop: it is the
# one command anybody runs without thinking. Two loops on one seed both sign at
# the on-chain `seq`, and two signatures from one Winternitz key let anyone
# forge a third. Set PERMAFROST_PUBLISHER_HOSTED=1 in .env at cutover and this
# refuses rather than reasons about it.
if [[ "${PERMAFROST_PUBLISHER_HOSTED:-}" == "1" ]]; then
  echo "  publisher loop: NOT started -- PERMAFROST_PUBLISHER_HOSTED=1."
  echo "    The hosted publisher is the only one allowed to sign. Starting a"
  echo "    second loop on this seed would sign a position the host is also"
  echo "    signing, and that is the one mistake with no recovery."
  echo "    Unset it only if the host has been permanently stopped first."
# `ps -eo pid,args`, not `pgrep -f`: inside a command substitution, pgrep -f
# matches its own command line and reports a loop that is not running. That
# false positive hid a dead publisher for an hour on 2026-12-12.
elif ps -eo pid,args | grep -qE 'oracle-publisher run$'; then
  echo "  publisher loop: already running, reusing it (see the note at the top)"
else
  start "publisher loop" "$LOG_DIR/publisher.log" "$PUBLISHER" run
fi

if listening "$API_PORT"; then
  echo "  API: port $API_PORT already serving, reusing it"
else
  start "API" "$LOG_DIR/api.log" "$PUBLISHER" serve
fi

if listening "$WEB_PORT"; then
  echo "  frontend: port $WEB_PORT already serving, reusing it"
elif our_dev_server; then
  # A second dev server on another port would still share app/.next with the
  # first, and they overwrite each other's build output: the running one starts
  # answering 500 with "ENOENT .next/server/app/page.js" and only a clean
  # restart fixes it. Found by starting one on 3099 beside one on 3000.
  echo "  frontend: a dev server is already running on another port." >&2
  echo "  Two share app/.next and corrupt each other, so this one is not" >&2
  echo "  starting. Stop the other first, or use its port." >&2
  exit 1
else
  start "frontend" "$LOG_DIR/web.log" \
    bash -c "cd app && exec npm run dev -- --port $WEB_PORT"
fi

# --- wait for the oracle to be fresh ----------------------------------------

# "Green" is not cosmetic: /health measures every feed against the same
# MAX_STALENESS_SECS the program enforces, so a red feed is one the vault would
# refuse to spend against.
echo
echo "Waiting for /health (every feed inside the staleness bound)..."
deadline=$(( $(date +%s) + HEALTH_TIMEOUT_SECS ))
green=0
while :; do
  if body=$(curl -fsS --max-time 5 "$API_BASE/health" 2>/dev/null); then
    if python3 - "$body" <<'PY' ; then
import json, sys
health = json.loads(sys.argv[1])
cells = []
for feed in health.get("feeds", []):
    age = feed.get("age_secs")
    if feed.get("ok"):
        state = "ok"
    elif age is None:
        state = "none yet"
    else:
        state = str(age) + "s old"
    cells.append(feed.get("label", "?") + " " + state)
print("  " + "   ".join(cells))
sys.exit(0 if health.get("ok") else 1)
PY
      green=1
      break
    fi
  else
    echo "  API not answering yet"
  fi
  if (( $(date +%s) >= deadline )); then
    echo
    echo "Not green after ${HEALTH_TIMEOUT_SECS}s. The pages will load, but the vault"
    echo "will refuse to spend against a stale feed. Check $LOG_DIR/publisher.log:"
    echo "  a CoinGecko key problem, an RPC that rate-limits, or a relayer with no SOL"
    echo "  all look like this."
    break
  fi
  sleep 5
done

# --- what to look at ---------------------------------------------------------

web="http://localhost:$WEB_PORT"
echo
if (( green )); then
  echo "Up, and every feed is fresh."
else
  echo "Up, with a stale oracle."
fi
cat <<EOF

  Scanner   $web/              what a quantum attack would cost this wallet
  Oracle    $web/oracle        live feeds, dual signatures, verify in-browser
  Vault     $web/vault         create, deposit, spend two ways, lock down
  API       $API_BASE/health   and /feeds, /feeds/sol-usd/latest

Three minutes, in order:

  1. /oracle -- pick a feed, press Verify. The ML-DSA-65 attestation and the
     Winternitz signature are both checked in the browser, by WASM built from
     the same Rust the program verifies with. Watch seq advance by one each
     round: that is a one-time key being retired.
  2. / -- paste a wallet (or use the example). Every token priced through
     CoinGecko, totalled in integers, with the SOL balance offered as a vault
     deposit.
  3. /vault -- create one, write down the 24 words, deposit, then spend the
     same SOL twice over: once with the Ed25519 hot key under its USD/day cap,
     once with a Winternitz signature made from the phrase. Lock down makes it
     PQ-only, and that is one-way.
EOF

if command -v hostname >/dev/null 2>&1; then
  ip=$(hostname -I 2>/dev/null | awk '{print $1}')
  [[ -n "${ip:-}" ]] && echo "On WSL, from a Windows browser: http://$ip:$WEB_PORT"
fi

if (( ${#started[@]} == 0 )); then
  echo
  echo "Everything was already running; this script started nothing, so it is"
  echo "stopping nothing. Ctrl-C here is safe."
  trap - INT TERM EXIT
  exit 0
fi

echo
echo "Ctrl-C to stop the ${#started[@]} process(es) this script started."
wait
