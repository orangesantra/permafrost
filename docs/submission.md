# Submission — Long Tail, a CoinGecko API Hackathon on Solana

Copy for the Earn listing. Every number here is measured, not estimated;
`docs/measurements.md` says how each was taken.

---

## One line

A quantum-safe price oracle for long-tail Solana tokens, and a vault that caps
what the breakable key can move.

## Short description (~60 words)

Permafrost signs CoinGecko prices with a Winternitz one-time signature that a
Solana program verifies **on-chain**, plus an ML-DSA-65 attestation for
off-chain consumers. Those prices then enforce a USD-per-day ceiling on a
vault's Ed25519 hot key, while a hash-based key stays uncapped and can flip the
vault to post-quantum-only. Five live devnet feeds, three of them long-tail SPL
tokens no mainstream oracle covers.

## Full description

Every Solana address *is* an Ed25519 public key, so every wallet's key is
exposed from its first transaction. Shor's algorithm breaks Ed25519. Permafrost
takes the part of that problem a program can actually address, and does it with
CoinGecko as the price source.

**The oracle.** A publisher fetches prices, signs the canonical bytes with a
Winternitz one-time signature, and submits them. The program verifies the
signature itself — 34,319 CU, about 2.5% of a transaction's ceiling — and
rotates to the key that payload committed to. There is no local counter: the
on-chain `seq` *is* the key position, so two publishers cannot drift into
signing twice at one position. The same payload carries an ML-DSA-65 (FIPS 204)
signature for consumers that cannot run the on-chain check.

**The vault.** Deposits sit behind two keys. The Ed25519 hot key spends freely
up to a USD-per-day ceiling, priced by the oracle at the moment of the
withdrawal and refused if the feed is older than 180 seconds — the same bound
the program enforces. The hash-based key, derived from a 24-word phrase, is
uncapped and can `lockdown` the vault to PQ-only. That is one-way: after it, the
quantum-vulnerable path is dead and the hash-based one still works. Exercised on
devnet end to end, including both refusals.

**The scanner.** Paste any wallet and see what an attack on Ed25519 would be
worth against it today: every SPL and Token-2022 holding priced through
CoinGecko, totalled in exact integer arithmetic, with the SOL balance offered
straight to a vault deposit.

## How CoinGecko is used

Not one endpoint behind a cache — four, each for a different reason.

| Endpoint | Used for |
|---|---|
| `/simple/price` | SOL and BTC, with `include_last_updated_at` so the signed message carries CoinGecko's own timestamp alongside the publisher's |
| `/onchain/simple/networks/solana/token_price/{mint}` | the long-tail feeds, which `/simple/price` has no id for |
| `/onchain/networks/solana/tokens/multi/{mints}` | the scanner's names, symbols and decimals, batched |
| `/onchain/networks/solana/tokens/{mint}` | a single token's metadata |

One more was used by hand rather than by code: `/onchain/.../trending_pools`
chose which long-tail mints to carry, on 2026-12-09. Each resulting feed has a
liquidity floor in `feeds.toml`, and the publisher skips a feed rather than
signing a price below it. The scanner's calls all run **server-side**, so no API
key reaches the browser.

Prices never touch an `f64`. The `/onchain` endpoint returns a decimal
**string** — a real one carries up to 45 significant digits, where a double holds 15,
and the lost digits would be inside the signature. `/simple/price` returns a
JSON *number*, which is the subtler hazard: deserialising it would round it
before anyone noticed. It is read through serde_json's `RawValue` to keep the
literal text, and parsed into a mantissa and exponent by the same `pq-core`
function.

Long-tail support is the point rather than a feature: three of the five live
feeds are SPL mints that mainstream oracles do not price at all, and the
`/onchain` endpoints are the only reason a quantum-safe feed for them can exist.

## Try it

```sh
git clone <repo> && cd permafrost
cp .env.example .env     # CoinGecko key, devnet RPC, two 32-byte seeds
./scripts/demo.sh
```

One command brings up the publisher, the API and the frontend, waits until every
feed is inside the staleness bound, and prints the URLs. Verified from a clean
clone: `npm ci`, the WASM gate, typecheck, `next build` and `anchor build` all
pass with nothing but the repo and a `.env`.

- `/oracle` — pick a feed, press **Verify**. Both signatures are checked in your
  browser, by WASM built from the same Rust the program verifies with.
- `/` — paste a wallet, see the exposure.
- `/vault` — create one, keep the 24 words, deposit, spend both ways, lock down.

## What is proven, and how

| | |
|---|---|
| Program | `D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD`, devnet, IDL published on-chain |
| Live feeds | 5, updating on a loop; 3 are long-tail SPL mints |
| Rust tests | **61** across 8 targets, LiteSVM for every instruction and every error |
| Frontend checks | **171** against live devnet — the vault's by `simulateTransaction`, so one-time keys survive and negative cases repeat |
| Cross-language gates | 2, holding Rust ↔ JS and wasm32 ↔ native to byte equality |
| `update_price` | 37,818 CU, 1,185 of 1,232 bytes |
| `withdraw_pq` | 38,552 CU, 1,190 of 1,232 bytes |
| Browser signing | 1.87 ms mean over 300 signatures |

## What it does not do

Stated here because a verifiability claim that hides its edges is worth less
than one that does not.

- Every Solana transaction still needs an Ed25519 **fee payer**. Authorisation
  is quantum-safe; paying for the packet is not. Breaking a relayer's key spends
  that relayer's SOL and forges nothing, because the signed message binds
  amount, destination and the next key.
- Validator consensus is Ed25519. Out of scope for any program.
- The scanner reads balances from **mainnet**, where the prices exist; the
  program, feeds and vaults are on **devnet**. Each page's footer says which.
- The browser keeps the recovery phrase encrypted under a password. That is a
  convenience, not a backup — the 24 words are the only copy that survives
  clearing site data.
- The Winternitz implementation is **unaudited**, by its own README. Devnet
  only. Not for production funds.

## Demo video, three minutes

1. **0:00 — the problem.** `/` with a real wallet. "$500k secured by a key
   that's already public." Scroll the long-tail rows; most of them have no
   oracle price anywhere but CoinGecko.
2. **0:40 — the oracle.** `/oracle`, pick a long-tail feed, press Verify: four
   checks go green in the browser. Tick **tamper** and flip one byte — ML-DSA,
   Winternitz and the chain comparison all go red together. Point at `seq`
   advancing: a one-time key being retired every round.
3. **1:40 — the vault.** Deposit. Spend with the wallet under the cap, and
   watch the remaining allowance fall by the oracle's price. Then ask for more
   than the cap: refused, with the figure the program computed.
4. **2:30 — the point.** Spend the same SOL with the 24-word phrase instead, no
   wallet involved. Press **Lock down**. Try the wallet again: `VaultLocked`.
   Try the phrase again: works. The breakable path is gone and the vault still
   spends.

## Deployed frontend

Live on Vercel, built from `app/`:

```
https://app-sigma-two-34.vercel.app
```

That alias is public. The team-scoped one
(`app-shubhams-projects-1cc42832.vercel.app`) answers 302 to a login, and so do
preview URLs, because the project has Vercel Authentication on — use the alias
above for anything a judge will open.

Build-time configuration, all three required or the build fails loudly in
`env.ts`:

| Variable | Value used | Why |
|---|---|---|
| `NEXT_PUBLIC_PROGRAM_ID` | `D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD` | the devnet program |
| `NEXT_PUBLIC_RPC_URL` | `https://api.devnet.solana.com` | the public endpoint on purpose: `NEXT_PUBLIC_*` is compiled into the client bundle, so a keyed RPC URL would be published with it. Verified absent from every served chunk |
| `NEXT_PUBLIC_API_BASE` | `https://p01--permafrost--ms2nzmqvrltd.code.run` | the hosted publisher; see below |

`app/.vercelignore` is what makes this deployable at all. It replaces
`.gitignore` for upload decisions, which cuts both ways: `app/public/pq/` is
gitignored but has to ship, because Vercel runs `next build` and not
`npm run wasm` (which needs Rust and wasm-pack), and every secret has to be
named explicitly because `.gitignore` is no longer doing it. Verified after
deploying: `/pq/pq_wasm_bg.wasm` serves 128,531 bytes, the same as the local
build, and no chunk mentions a key.

### Two things to know about this deployment

**The publisher is hosted, not tunnelled.** `/` and `/oracle` read the
publisher's HTTP API, and `NEXT_PUBLIC_API_BASE` is a *public* variable, so the
visitor's own browser makes that call — it has to resolve from the visitor's
machine, not mine. It ran behind a Cloudflare quick tunnel until 2026-12-12,
which worked but gets a fresh hostname on every restart, and twice lost one to a
WSL restart. It now runs on Northflank: one replica, a 2 GB persistent volume at
`/data`, no sleep. One replica is not a cost decision — two signing loops on one
seed would both sign at the on-chain `seq`, and two signatures from one
Winternitz key let anyone forge a third. Attaching a volume makes the platform
enforce that rather than leaving it to me. `/vault` reads the chain directly
through `NEXT_PUBLIC_RPC_URL` and is unaffected either way.

The cutover is written up in `docs/hosting.md` §4.0, including the check that
made it safe: the laptop's `publisher-state/pending/` had to be *empty*. A dead
loop and an empty `pending/` are different claims — the host started on an empty
volume, and `classify(None, seq)` returns `Fresh`, so a signed-but-unconfirmed
payload would have been re-signed at the same key position by the new host.

**`/oracle` survives the publisher being unreachable.** Rather than showing an
error, it falls back to reading the five feed accounts straight off devnet, so
price, `seq`, publish age and next signing key all still render. Proved by
stopping the API outright (health `000`) and watching all five feeds render live
devnet prices, with `seq` advancing mid-test. `npm run verify:offline` asserts
every fallback address decodes to a feed carrying this publisher's id.

Verified from the production origin on 2026-12-12, before pointing the build at
the hosted publisher: every endpoint the frontend calls (`/health`, `/feeds`,
`/feeds/{key}/latest`, `/feeds/{key}/history`, `/scan`, `POST /rpc`) answers
200, and the CORS preflight returns `access-control-allow-origin: *` with
`access-control-allow-methods: GET,HEAD,POST` and
`access-control-allow-headers: content-type` — the preflight is what a browser
actually enforces, and POST plus `content-type` both have to be allowed or
`/rpc` is blocked before it leaves the browser. After the redeploy, the
`code.run` hostname is present in a served chunk, and no chunk mentions
`127.0.0.1` or any `trycloudflare.com` hostname.

**The scanner reads mainnet through the publisher, not directly.** `/` scans a
wallet for quantum-exposed holdings, which means reading mainnet balances —
CoinGecko prices mainnet mints, so a devnet balance has no price to look up. It
used to do that straight from the browser against the shared public endpoint,
which answers a handful of requests and then returns `403`, so the page failed
for everyone. Setting `NEXT_PUBLIC_SCAN_RPC_URL` to a keyed endpoint is the
obvious fix and the wrong one: that value is compiled into the client bundle, so
it publishes the key. The publisher now exposes `POST /rpc`, configured by
`SCAN_RPC_URL` in its own environment, forwarding only the three read methods
the scanner calls. See `docs/threat-model.md` §7 for what bounds it.

The alternative — actually hosting the publisher — stays unattempted on purpose.
It is a long-running process that holds the signing seeds and keeps
`publisher-state/` on disk, and, the part that matters, **it must be a
singleton.** Two instances sharing a seed would both sign at the same key
position, and two signatures under one Winternitz key let anyone forge a third.
Whatever hosts it, the local loop has to stop first. A tunnel keeps the
singleton property for free, because there is still exactly one publisher.

**Pushing to GitHub creates a failed deployment every time.** A Git integration
is connected, and it clones the repo and builds from the *root*, where there is
no `package.json` with Next in it:

```
Error: [NEXT_NO_VERSION] No Next.js version detected.
```

Those failures are noise rather than breakage — a failed build does not move the
production alias, so the live URL above keeps serving the last good deploy — but
the dashboard fills with red. Fix by setting the project's **Root Directory** to
`app`, or by disconnecting the Git integration and deploying with
`vercel deploy --prod` from `app/`.

The three variables are now set on the project itself (Production and Preview),
not just passed per-deploy, so a build that does run has what it needs.
