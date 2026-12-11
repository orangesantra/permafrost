#!/usr/bin/env bash
# Bootstrap an always-free VM to run the publisher. Run ON the VM, as a user
# with sudo. Idempotent: safe to re-run.
#
#     ./deploy/vm/setup.sh
#
# It does NOT start the signing loop. It leaves PERMAFROST_REFUSE_TO_SIGN=1 in
# place so the host serves the API while your laptop is still the one signing.
# docs/hosting.md §4 is the cutover, and §4.3 is the step with no undo.
set -euo pipefail

cd "$(dirname "$0")"
here=$(pwd -P)

say() { printf '\n==> %s\n' "$*"; }

# Config and DNS are checked BEFORE anything is installed: a missing seed or an
# unresolved domain should not cost a docker install and a 4 GB swapfile first.
# PERMAFROST_SETUP_CHECK_ONLY=1 stops after those checks, which is also how
# this script is tested without a VM.

# ------------------------------------------------------------- env file ----
if [[ ! -f "$here/publisher.env" ]]; then
  say "creating publisher.env — fill it in before starting"
  cat > "$here/publisher.env" <<'ENV'
# Secrets. This file is gitignored; keep it that way.
PUBLISHER_DOMAIN=your-name.duckdns.org

ORACLE_WOTS_SEED_HEX=
ORACLE_MLDSA_SEED_HEX=
RELAYER_KEYPAIR_JSON=
COINGECKO_API_KEY=
COINGECKO_BASE_URL=https://pro-api.coingecko.com/api/v3
COINGECKO_KEY_HEADER=x-cg-pro-api-key
SOLANA_RPC_URL=https://api.devnet.solana.com
SCAN_RPC_URL=https://api.mainnet-beta.solana.com
PROGRAM_ID=D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD
PUBLISH_INTERVAL_SECS=60

# Leave this at 1 until docs/hosting.md §4.3 is done. It makes this host serve
# the API without signing, so there is never a moment when two loops are live.
PERMAFROST_REFUSE_TO_SIGN=1
ENV
  chmod 600 "$here/publisher.env"
  echo "    wrote $here/publisher.env (mode 600). Fill it in, then re-run."
  exit 0
fi

missing=()
for key in PUBLISHER_DOMAIN ORACLE_WOTS_SEED_HEX ORACLE_MLDSA_SEED_HEX RELAYER_KEYPAIR_JSON COINGECKO_API_KEY; do
  grep -qE "^${key}=.+" "$here/publisher.env" || missing+=("$key")
done
if (( ${#missing[@]} )); then
  echo "Empty in publisher.env: ${missing[*]}" >&2
  exit 1
fi

# ----------------------------------------------------------------- DNS -----
domain=$(grep -E '^PUBLISHER_DOMAIN=' "$here/publisher.env" | cut -d= -f2-)
say "checking $domain resolves to this VM"
public_ip=$(curl -fsS --max-time 10 https://api.ipify.org || echo '')
# `ahostsv4`, not `hosts`: the latter returns the AAAA record when one exists,
# which is then compared against an IPv4 public IP and always mismatches. That
# produced a confusing warning for a domain whose A record was perfectly
# correct. Caddy's HTTP-01 challenge is what matters here, and it is answered
# over whichever family the ACME server reaches — but the check should compare
# like with like rather than cry wolf.
resolved=$(getent ahostsv4 "$domain" 2>/dev/null | awk '{print $1}' | head -1 || echo '')
if [[ -z "$resolved" ]]; then
  echo "    $domain does not resolve. Point it at $public_ip first," >&2
  echo "    or Let's Encrypt cannot issue a certificate and nothing serves HTTPS." >&2
  exit 1
fi
if [[ -n "$public_ip" && "$resolved" != "$public_ip" ]]; then
  echo "    WARNING: $domain -> $resolved but this VM is $public_ip." >&2
  echo "    The ACME challenge will fail until they match." >&2
fi
echo "    $domain -> $resolved"

if [[ -n "${PERMAFROST_SETUP_CHECK_ONLY:-}" ]]; then
  say "check-only: configuration and DNS look usable; stopping before any system change"
  exit 0
fi

# ---------------------------------------------------------------- swap -----
# The free micro instances have 1 GB of RAM. Compiling the publisher pulls in
# reqwest, tokio and ml-dsa; rustc needs more than that and the build dies with
# a bare "signal: 9, SIGKILL" that names neither the cause nor the fix. Swap is
# slow and entirely adequate for a one-time build.
total_kb=$(awk '/MemTotal/ {print $2}' /proc/meminfo)
if (( total_kb < 2000000 )) && ! swapon --show | grep -q .; then
  say "only $((total_kb/1024)) MB RAM and no swap; adding 4 GB so the build does not get OOM-killed"
  sudo fallocate -l 4G /swapfile || sudo dd if=/dev/zero of=/swapfile bs=1M count=4096
  sudo chmod 600 /swapfile
  sudo mkswap /swapfile
  sudo swapon /swapfile
  grep -q '^/swapfile' /etc/fstab || echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab >/dev/null
else
  say "memory looks fine ($((total_kb/1024)) MB, swap: $(swapon --show --noheadings | wc -l) device(s))"
fi

# -------------------------------------------------------------- docker -----
if ! command -v docker >/dev/null 2>&1; then
  say "installing docker"
  curl -fsSL https://get.docker.com | sudo sh
  sudo usermod -aG docker "$USER"
  echo "    added $USER to the docker group — log out and back in, then re-run this."
fi
# Without this, nothing comes back after a VM reboot, which is the entire
# reason for moving off the laptop.
sudo systemctl enable --now docker

# ------------------------------------------------------------- firewall ----
# Oracle Cloud's Ubuntu images ship iptables rules that drop everything except
# SSH, *in addition to* the VCN security list. Opening the security list in the
# web console and stopping there is the single most common reason a correct
# deployment is unreachable.
if command -v iptables >/dev/null 2>&1; then
  say "opening 80 and 443 in the host firewall"
  for port in 80 443; do
    sudo iptables -C INPUT -p tcp --dport "$port" -j ACCEPT 2>/dev/null \
      || sudo iptables -I INPUT 6 -p tcp --dport "$port" -j ACCEPT
  done
  if command -v netfilter-persistent >/dev/null 2>&1; then
    sudo netfilter-persistent save
  else
    echo "    NOTE: install iptables-persistent or these rules vanish on reboot:"
    echo "          sudo apt-get install -y iptables-persistent"
  fi
fi
echo "    Also open 80 and 443 in the cloud console's security list / firewall rules."
echo "    Both layers must allow it. Neither one alone is enough."

# --------------------------------------------------------------- start -----
say "building and starting (first build is slow on a micro: 20-40 min)"
docker compose -f "$here/docker-compose.yml" up -d --build

say "done"
echo "    docker compose -f $here/docker-compose.yml logs -f"
echo "    curl https://$domain/health"
echo
echo "    The signing loop is NOT running: PERMAFROST_REFUSE_TO_SIGN is set."
echo "    Follow docs/hosting.md §4 to hand signing over. §4.3 has no undo."
