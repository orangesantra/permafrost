#!/usr/bin/env bash
# Re-point the deployed frontend at a new publisher URL.
#
# A Cloudflare quick tunnel gets a fresh hostname every restart, and
# NEXT_PUBLIC_API_BASE is compiled into the client bundle — so a new tunnel
# needs a rebuild, not just a restart. This does the whole sequence and
# verifies the result, because "it deployed" and "it serves the new URL" are
# different claims.
#
#   ./scripts/point-at-tunnel.sh https://something.trycloudflare.com
#
# Needs the vercel CLI, logged in, and app/ linked to the project.
set -euo pipefail

URL="${1:-}"
PUBLIC_ALIAS="https://app-sigma-two-34.vercel.app"

if [[ -z "$URL" ]]; then
  echo "usage: $0 <https://publisher-base-url>" >&2
  exit 64
fi
if [[ "$URL" != https://* ]]; then
  echo "refusing: must be https — the page is served over https and a" >&2
  echo "http base would be blocked as mixed content." >&2
  exit 64
fi
URL="${URL%/}"

cd "$(dirname "$0")/.."
HOST="${URL#https://}"

echo "==> checking $URL is actually serving the publisher"
if ! curl -fsS --max-time 30 "$URL/health" | grep -q '"ok":true'; then
  echo "refusing: $URL/health did not return ok. Is the tunnel up and the" >&2
  echo "publisher running? Deploying against a dead URL just breaks the" >&2
  echo "pages that work today." >&2
  exit 1
fi

echo "==> checking CORS lets a browser on the deployed origin call it"
acao=$(curl -fsS -X OPTIONS -D - -o /dev/null --max-time 30 \
  -H "Origin: $PUBLIC_ALIAS" \
  -H 'Access-Control-Request-Method: GET' \
  "$URL/feeds" | tr -d '\r' | awk -F': ' '/^[Aa]ccess-[Cc]ontrol-[Aa]llow-[Oo]rigin/{print $2}')
if [[ "$acao" != "*" && "$acao" != "$PUBLIC_ALIAS" ]]; then
  echo "refusing: preflight returned allow-origin '${acao:-none}'." >&2
  echo "The browser would block every call even though curl succeeds." >&2
  exit 1
fi

echo "==> setting NEXT_PUBLIC_API_BASE on the project"
for env in production preview; do
  printf '%s' "$URL" | (cd app && vercel env add NEXT_PUBLIC_API_BASE "$env" --force >/dev/null 2>&1) \
    && echo "    $env ok" || { echo "    $env FAILED" >&2; exit 1; }
done

echo "==> deploying to production (rebuild: the URL is compiled in)"
(cd app && vercel deploy --prod --yes >/dev/null)

echo "==> verifying the served bundle really carries $HOST"
page=$(curl -fsS --max-time 30 "$PUBLIC_ALIAS/oracle")
found=no
while read -r chunk; do
  [[ -z "$chunk" ]] && continue
  if curl -fsS --max-time 30 "$PUBLIC_ALIAS$chunk" | grep -qF "$HOST"; then
    found=yes
    break
  fi
done < <(grep -oE '/_next/static/[a-zA-Z0-9/_.-]+\.js' <<<"$page" | sort -u)

if [[ "$found" != yes ]]; then
  echo "deployed, but no served chunk mentions $HOST." >&2
  echo "The build probably used a cached env value. Check 'vercel env ls'." >&2
  exit 1
fi

echo
echo "done. $PUBLIC_ALIAS now talks to $URL"
if [[ "$HOST" == *.trycloudflare.com ]]; then
  echo "This is a quick tunnel: leave it running. When it stops, the hostname"
  echo "is gone for good and / and /oracle go dark until you re-point them."
else
  echo "This is a hosted publisher, so nothing on your laptop needs to stay up."
  echo "Keep PERMAFROST_PUBLISHER_HOSTED=1 in .env: it is what stops demo.sh"
  echo "from starting a second signing loop against the same seed."
fi
