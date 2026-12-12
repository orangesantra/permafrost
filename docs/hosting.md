# Hosting the publisher

The frontend is on Vercel and the program is on devnet, but the publisher runs
on a laptop. When that laptop sleeps — or WSL restarts, which it did at
2026-12-12 01:45 — the signing loop, the API and the tunnel all stop together.
This is how to move it somewhere that does not sleep.

**Read §1 before running anything.** The cutover has exactly one unrecoverable
mistake in it, and it is easy to make by accident.

---

## 1. The one rule: never two signing loops

The publisher derives each Winternitz key as `KDF(seed, feed_id, seq)`, and
`seq` is read **from the chain**, not from a local counter. That is what makes
a crash safe: a restarted publisher reads the same `seq` and re-signs the same
position only if nothing landed.

It is also what makes two publishers catastrophic. Both read `seq = N`, both
sign *different* payloads at position N, and a Winternitz key that signs twice
leaks enough to forge a third signature. There is no recovery: the feed is
permanently forgeable and the only fix is a new seed and new feed addresses.

So the migration is not "start the new one and turn off the old one". It is:

```
stop the old one  →  prove nothing is in flight  →  start the new one
```

The dangerous window is a signature that was signed and broadcast but has not
yet confirmed. If it lands *after* the hosted publisher reads `seq`, both have
signed position N. §4 is written to close that window; do not shorten it.

---

## 2. What moves

| Thing | Where it is now | How it travels |
|---|---|---|
| `ORACLE_WOTS_SEED_HEX` | `.env` | host secret |
| `ORACLE_MLDSA_SEED_HEX` | `.env` | host secret |
| relayer keypair | `keys/relayer.json` | host secret as `RELAYER_KEYPAIR_JSON` (the same 64-number JSON array, pasted as a value) |
| `COINGECKO_API_KEY`, `COINGECKO_BASE_URL`, `COINGECKO_KEY_HEADER` | `.env` | host secrets |
| `SOLANA_RPC_URL` | `.env` | host secret (it may carry a key) |
| `SCAN_RPC_URL` | `.env` | host secret — mainnet, for `POST /rpc` |
| `publisher-state/` | laptop disk | **optional**, see §5 |
| `feeds.toml` | repo | baked into the image |
| `PROGRAM_ID` | `.env` | already in `fly.toml` |

`RELAYER_KEYPAIR_JSON` exists because hosts hand out environment variables, not
files. `chain::load_payer` prefers it and falls back to the path, so nothing
changes locally. Neither branch ever logs the value.

**Be honest about what this costs.** The signing seeds move onto a machine you
do not own. For a devnet oracle with no value behind it that is a reasonable
trade for not depending on a laptop — but it is a real one, and it is not
reversible by deleting the secret later. If the host is compromised, whoever
holds the seed can sign prices for these feeds forever.

---

## 2a. Northflank — the recommended host

The least painful of the options, and the one this project ended up using.
Free Sandbox is always-on (it does not sleep), runs Docker, gives a persistent
volume, terminates TLS for you, and connects to a private GitHub repo over
OAuth.

Compared with a VM it removes every piece of yak-shaving in §2d: no VCN, no
subnets, no public-IP toggle, no SSH keys, no security lists, no DuckDNS, no
Let's Encrypt, no Caddy, and no 4 GB swapfile to survive a 1 GB build. Only
`deploy/Dockerfile` and `deploy/entrypoint.sh` are used; `deploy/vm/*` is not.

1. **Create Service → Build from Git repository** → the `permafrost` repo.
2. Build type **Dockerfile**, path `deploy/Dockerfile`, **build context `/`** —
   the repo root, not `deploy/`. pq-core is a path dependency and the root
   `Cargo.toml` is needed to resolve its inherited `edition.workspace`.
3. **Port 8080**, public HTTPS. (`entrypoint.sh` also honours an injected
   `PORT` if the platform sets one.)
4. **Instances: 1.** Never raise it. Two instances share one seed and both sign
   at the on-chain `seq`; two signatures from one Winternitz key let anyone
   forge a third.
5. **Volume mounted at `/data`.** Not optional — it holds the write-ahead
   record, and §5 explains what losing it between a broadcast and its
   confirmation costs.
6. Environment from §2, plus `PERMAFROST_REFUSE_TO_SIGN=1` for the first
   deploy.

Then §4 for the cutover, and §4.5 to point the frontend at the URL Northflank
gives you.

**Watch the volume size.** History grows about 32 MB/day (§5a). A 2 GB volume
is roughly two months; 0.5 GB is about two weeks. Neither is a problem for a
demo, but a full volume means failed writes, and the write-ahead record is a
write.

## 2b. Render

Render needs a **Starter** instance, not Free. Free has no persistent disk and
spins down when idle, and both halves of that are the same problem: the
publisher writes a signed payload to disk *before* broadcasting, so a restart
between broadcast and confirmation rebroadcasts those bytes rather than signing
again. With no disk, `classify(None, seq)` returns `Fresh`, the publisher
fetches a new price and signs a **second payload at the same Winternitz
position**. Idle spin-down turns that restart from rare into routine.

`deploy/render.yaml` is a blueprint for exactly this. In the dashboard:
**New → Blueprint → select this repo**. Render reads the file, creates the
service with the disk at `/data`, and prompts for the seven `sync: false`
secrets so none of them lands in the repo.

If you would rather click through it by hand: **New → Web Service**, Docker
runtime, Dockerfile path `./deploy/Dockerfile`, Docker build context `.` (the
repo root — the build needs the root `Cargo.toml`), Starter plan, a 1 GB disk
mounted at `/data`, health check path `/health`, one instance, and the
environment from §2.

Render assigns `PORT` and routes only to it; `deploy/entrypoint.sh` binds
`0.0.0.0:$PORT` when the host sets it and falls back to 8080 otherwise. Binding
the wrong port looks exactly like a crashed service — healthy container, no
traffic — so it is handled rather than configured.

The repo is private, so Render needs GitHub access granted to it before the
blueprint can read this file.

## 2c. Railway

Railway is the cheaper of the two and, more usefully, the safer: **a Railway
service with a Volume cannot run replicas.** The platform refuses the one
mistake this document is written to prevent, rather than leaving it to a
dropdown. Its serverless sleep is also off by default, and even enabled it
triggers on *outbound* silence for ten minutes — this publisher calls CoinGecko
every sixty seconds, so it would never qualify.

`railway.json` at the repo root pins `numReplicas: 1`,
`sleepApplication: false`, the Dockerfile path and the `/health` check.

1. **New Project → Deploy from GitHub repo** → this repo (grant access; it is
   private).
2. Railway reads `railway.json` and builds `deploy/Dockerfile` from the repo
   root. No build command to set.
3. **Add a Volume**, mount path **`/data`**, size **5 GB** — Hobby's maximum,
   and the reason is §5a.
4. **Variables**: everything in §2. Railway injects `PORT`;
   `deploy/entrypoint.sh` binds it.
5. Set `PERMAFROST_REFUSE_TO_SIGN=1` for the first deploy, then follow §4.

Measured cost on this workload — 78 MB RSS and 1.9% of a core across both
processes, debug builds — is roughly $1.91/month at Railway's ~$10/GB-month RAM
and ~$20/vCPU-month, including a 5 GB volume. That fits inside Hobby's $5
credit with room to spare.

## 5a. History grows, and nothing prunes it

`publisher-state/history/<slug>.jsonl` is append-only: one attestation per feed
per interval, about 4.6 KB each. Measured on 2026-12-12 after 55 hours of
running: 15.3 MB per feed, **73 MB total, about 32 MB/day**.

Nothing deletes old records. A 1 GB volume fills in roughly a month; Railway
Hobby's 5 GB maximum lasts about five. Size the volume at 5 GB and the
hackathon is covered several times over, but this is a cliff rather than a
slope — when the volume fills, writes fail, and the write-ahead record is a
write.

`read_history` is O(file): it parses every line and discards all but `limit`.
Measured at 15.3 MB it costs 0.17 s and no observable memory growth, so it is
not a problem today, but it degrades linearly with the same growth. If this
outlives the hackathon, the fix is to keep only the last `limit` lines before
parsing — bounded memory, and the parse cost stops tracking file size.

## 2d. A free always-on VM (Oracle Cloud, GCP, any box)

The only genuinely free way to keep all three pages working with the laptop
off. Oracle Cloud Always Free and GCP's `e2-micro` are both permanently free
rather than trial credit.

**Pick the AMD micro, not the ARM A1.** Oracle reclaims *ARM* instances whose
CPU, network and memory all sit under 10% for seven days, and this publisher —
78 MB RSS, 1.9% of a core — is under all three. The 1 GB AMD `E2.1.Micro` is
not subject to that, and 1 GB is twelve times what the process needs.

Two things bite here that a PaaS handled for you:

**HTTPS is mandatory, not polish.** The frontend is served over HTTPS, and a
browser refuses to call an `http://` endpoint from an `https://` page. The
request never leaves the browser, so the page looks broken and no server log
has anything in it. `deploy/vm/Caddyfile` gets a Let's Encrypt certificate
automatically, which needs a domain pointing at the VM — a free DuckDNS
subdomain is enough.

**1 GB of RAM will not compile this.** rustc with reqwest, tokio and ml-dsa
needs more, and the build dies with a bare `signal: 9, SIGKILL` that names
neither cause nor fix. `deploy/vm/setup.sh` adds a 4 GB swapfile when it sees
under 2 GB and no swap. The first build then takes 20–40 minutes, once.

### Steps

```sh
# On the VM:
git clone https://github.com/<you>/permafrost.git && cd permafrost
./deploy/vm/setup.sh                      # writes deploy/vm/publisher.env, exits
vi deploy/vm/publisher.env                # fill in §2; leave REFUSE_TO_SIGN=1
PERMAFROST_SETUP_CHECK_ONLY=1 ./deploy/vm/setup.sh   # validates config + DNS, changes nothing
./deploy/vm/setup.sh                      # swap, docker, firewall, build, start
```

`publisher.env` is written mode 600 and is gitignored. The check-only run is
worth doing: it refuses on a missing seed or an unresolved domain *before*
installing docker and allocating a swapfile.

**Open 80 and 443 in both places.** Oracle's Ubuntu images ship iptables rules
that drop everything but SSH, *on top of* the VCN security list. Opening the
security list in the web console and stopping there is the most common reason a
correct deployment is unreachable. `setup.sh` does the host side and reminds
you about the console side; neither alone is enough.

The publisher's port is deliberately **not** published to the host — Caddy
reaches it over the compose network. `POST /rpc` is unauthenticated, and an
open port would make it a free RPC relay for anyone who portscans the IP.

Then §4, unchanged. Point the frontend at `https://<your-domain>` in §4.5.

### Reboots

`restart: unless-stopped` plus `systemctl enable docker` is what brings
everything back after the VM reboots — which is the entire point of moving off
the laptop. `setup.sh` enables it.

Never `docker compose up --scale publisher=2`.

## 3. Build and configure

```sh
fly launch --no-deploy --copy-config --config deploy/fly.toml   # set your own app name
fly volumes create permafrost_state --size 1 --region <region>
```

Then the secrets. **Type these in your own shell** — do not put them in a
script, a commit, or this file:

```sh
fly secrets set \
  ORACLE_WOTS_SEED_HEX=... \
  ORACLE_MLDSA_SEED_HEX=... \
  COINGECKO_API_KEY=... \
  COINGECKO_BASE_URL=https://pro-api.coingecko.com/api/v3 \
  COINGECKO_KEY_HEADER=x-cg-pro-api-key \
  SOLANA_RPC_URL=... \
  SCAN_RPC_URL=...

fly secrets set RELAYER_KEYPAIR_JSON="$(cat keys/relayer.json)"
```

`fly.toml` already sets `auto_stop_machines = false` and
`auto_start_machines = false`. **Leave them false.** Autostop would suspend the
signing loop whenever the API went idle; autostart means an inbound HTTP
request could bring a second signing loop up. Never run `fly scale count 2`.

---

## 4. The cutover

### 4.0 This was done on 2026-12-12 — what it actually looked like

Live host: `https://p01--permafrost--ms2nzmqvrltd.code.run` (Northflank free,
`orangesantra's team` / project `default`, 1 replica, 2 GB volume at `/data`).

The laptop loop had already died at 20:41 UTC on 2026-12-11 — a WSL restart —
so there was never a window with two live loops. The checks below still ran,
because "no loop is running" and "no signature is in flight" are different
claims and only the second one makes it safe to sign:

| check | result |
|---|---|
| `publisher-state/pending/` on the laptop | **empty** — nothing signed-but-unconfirmed |
| on-chain `seq` vs last line of each history file | last signed **+ 1**, all five feeds |
| `/feeds` `publisher_id` on the host | `6f9ae002e5bd3312…`, matching the chain |
| `/data` writable by uid 10001 | yes — `drwxrwsr-x root publisher`, setgid |

The empty `pending/` is the one that mattered. The hosted publisher started
with an empty volume, and `classify(None, seq)` returns `Fresh` — so had a
signed-but-unconfirmed payload existed on the laptop, the host would have
fetched a new price and signed a **second** payload at that same position.

First hosted publish landed at exactly the predicted free positions — sol 1184,
btc 1188, spcx 1179, act 1181, stonk 1183 — which is also the only proof that
`ORACLE_WOTS_SEED_HEX` survived being re-pasted into another host. A mangled
seed derives a key that does not hash to the on-chain `next_key_hash`, so the
transaction is rejected and **no key position is consumed**; the failure mode
is a stuck retry loop, not a burned key.

Two gotchas worth keeping:

- `PERMAFROST_REFUSE_TO_SIGN` is tested with `-n`, so setting it to `0` still
  refuses to sign. It has to be **deleted**, not falsified.
- A mounted volume shadows the image's `mkdir /data && chown publisher`, so the
  build-time ownership does not apply. Northflank happened to mount it setgid
  `publisher`; another host may not. Check before letting anything sign.


### 4.1 Smoke-test the host while the laptop still signs

Deploy with signing disabled, so there is no window where both are live:

```sh
fly secrets set PERMAFROST_REFUSE_TO_SIGN=1
fly deploy --config deploy/fly.toml --dockerfile deploy/Dockerfile
fly open /health
```

`/health` should list all five feeds, reading the chain. The API serves; the
loop does not start. Check `/feeds` shows the **same `publisher_id`** as your
laptop does — a different one means a different seed, and the hosted publisher
would be writing to feeds nobody is watching.

### 4.2 Stop the laptop's loop

```sh
pkill -f 'oracle-publisher run'
ps -eo pid,args | grep 'oracle-publisher run' | grep -v grep   # must be empty
```

Use `ps -eo pid,args`, not `pgrep -f`: a `pgrep -f oracle-publisher` inside a
command substitution matches *its own command line* and reports a process that
is not there. That false positive cost an hour on 2026-12-12.

### 4.3 Prove nothing is in flight

Wait **two full publish intervals** (120 s at the default), then read each
feed's `seq` twice, 60 seconds apart:

```sh
curl -s https://<your-app>.fly.dev/health | python3 -m json.tool | grep -E 'label|seq'
sleep 60
curl -s https://<your-app>.fly.dev/health | python3 -m json.tool | grep -E 'label|seq'
```

Every `seq` must be **identical across the two reads**. If any advanced, a
transaction was still confirming — wait and repeat. Do not continue until two
consecutive reads agree. This is the step that closes the double-signing
window, and it is the only one in this document that cannot be undone if
skipped.

### 4.4 Let the host sign

```sh
fly secrets unset PERMAFROST_REFUSE_TO_SIGN   # this restarts the machine
fly logs
```

Within one interval the logs should show an update landing and `seq` advancing
by exactly one per feed. From here the laptop must never run
`oracle-publisher run` again — `scripts/demo.sh` starts it, so stop using that
script on this machine, or it will quietly recreate the one state this whole
document exists to prevent.

### 4.5 Point the frontend at the host

```sh
./scripts/point-at-tunnel.sh https://<your-app>.fly.dev
```

The script is named for the tunnel but does not care: it checks `/health`,
checks the CORS preflight, sets `NEXT_PUBLIC_API_BASE`, redeploys, and verifies
the hostname actually reached the served bundle. After this the Cloudflare
tunnel is no longer needed.

---

## 5. `publisher-state/`

It holds two things: the write-ahead record of a signature that was signed but
not yet confirmed, and the attestation history the `/oracle` chart draws.

**Losing it is safe.** `seq` comes from the chain, so a publisher with an empty
state directory signs at the correct next position — provided §4.3 was done,
which is exactly what §4.3 is for.

**Losing it costs the chart.** `/feeds/{key}/history` starts empty and refills
one point per interval. If you want continuity, copy it onto the volume before
§4.4 and after §4.2 — never while the laptop is still signing, or you will
copy a half-written record.

---

## 6. What this does and does not fix

Fixed: the laptop is no longer a dependency. All three pages work whether it is
on, asleep or gone.

Not fixed: the publisher is still a singleton, now a hosted one. If the machine
dies, prices stop until it comes back — and the correct response is to restart
*that* machine, never to start a second one. There is no failover design here,
deliberately: for this threat model an outage is recoverable and a duplicate
signer is not.

Also unchanged: `POST /rpc` stays unauthenticated and open to any origin, now
on a host with a public address rather than behind a tunnel. The allowlist and
the per-minute budget in `docs/threat-model.md` §7 are what bound it, and they
are worth re-reading before the endpoint is exposed permanently.
