#!/usr/bin/env bash
# Run the signing loop and the read-only API in one container, and die if
# either stops.
#
# They are one container and not two on purpose. `serve` reads the same
# publisher-state/ directory `run` writes, and a volume belongs to one machine
# — so splitting them means either shared storage or a stale API. More
# importantly, scaling this to two instances would run two signing loops
# against one seed, and two signatures at one Winternitz position let anyone
# forge a third. One container, one replica, always.
set -euo pipefail

# Render, Railway and Heroku-style hosts assign a port and route traffic only
# to that one. The Dockerfile's API_BIND default of 8080 is what a local `docker
# run` wants; PORT wins whenever the host sets it, because binding 8080 on a
# host that is routing to 10000 looks exactly like a crashed service -- the
# container is healthy and nothing reaches it.
if [[ -n "${PORT:-}" ]]; then
  export API_BIND="0.0.0.0:${PORT}"
  echo "host set PORT=${PORT}; binding API to ${API_BIND}"
fi

if [[ -n "${PERMAFROST_REFUSE_TO_SIGN:-}" ]]; then
  # An escape hatch for the migration: start the API only, so the hosted copy
  # can be smoke-tested while the laptop is still the one signing. Without it
  # there is a window where both loops are live.
  echo "PERMAFROST_REFUSE_TO_SIGN is set: serving the API only, not signing."
  exec oracle-publisher serve
fi

term() {
  echo "shutting down"
  kill -TERM "${run_pid:-}" "${serve_pid:-}" 2>/dev/null || true
  wait 2>/dev/null || true
  exit 0
}
trap term TERM INT

oracle-publisher run &
run_pid=$!
oracle-publisher serve &
serve_pid=$!

echo "publisher loop pid $run_pid, api pid $serve_pid"

# `wait -n` returns as soon as EITHER exits. A dead signing loop beside a live
# API is the worst state to sit in: /health keeps answering while the feeds go
# stale, so a monitor sees green and nobody notices prices stopped. Exiting
# makes the host restart the whole thing.
# `|| code=$?` because `set -e` would otherwise exit right here, skipping the
# message below. The exit status would still be right, but only by accident --
# and the log would say nothing about which half died.
code=0
wait -n "$run_pid" "$serve_pid" || code=$?
echo "a process exited with $code; stopping the container so the host restarts it"
kill -TERM "$run_pid" "$serve_pid" 2>/dev/null || true
wait 2>/dev/null || true
exit "${code:-1}"
