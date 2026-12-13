<!-- Diagrams are SVG under docs/img/. Several are animated; they render as a
     correct still frame anywhere animation is not supported. -->

![Permafrost](img/hero.svg)

# Architecture

Permafrost is three things that share one idea: **authorisation that a quantum
computer cannot forge, verified by the chain itself.**

- an **oracle** that signs CoinGecko prices with a hash-based one-time
  signature a Solana program verifies on-chain, plus an ML-DSA-65 attestation
  for consumers that cannot run that check;
- a **vault** where the quantum-vulnerable Ed25519 key is a USD-capped hot
  path and a hash-based key is the real owner;
- a **scanner** that prices what an address currently has secured by nothing
  but Ed25519.

This document is the whole protocol: every byte that is signed, every account
that is read, every check that refuses, and the measurement behind each number.

> **Status.** Devnet. Program
> [`D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD`](https://explorer.solana.com/address/D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD?cluster=devnet).
> The Winternitz implementation is unaudited by its own README. Not for
> production funds.
>
> Every figure here was produced by executed code. `docs/measurements.md` says
> how each was taken; `docs/decisions.md` says why the design is shaped this
> way, and **overrides `plan.md` wherever the two disagree.**

---

## Contents

1. [The problem, and the part a program can address](#1-the-problem-and-the-part-a-program-can-address)
2. [System map](#2-system-map)
3. [The one idea: a key that signs once](#3-the-one-idea-a-key-that-signs-once)
4. [What actually gets signed](#4-what-actually-gets-signed)
5. [The on-chain program](#5-the-on-chain-program)
6. [The oracle publisher](#6-the-oracle-publisher)
7. [The vault](#7-the-vault)
8. [The browser](#8-the-browser)
9. [Trust boundaries](#9-trust-boundaries)
10. [One definition per signed byte](#10-one-definition-per-signed-byte)
11. [Every number in one place](#11-every-number-in-one-place)
12. [What proves it works](#12-what-proves-it-works)

---

## 1. The problem, and the part a program can address

A Solana address **is** an Ed25519 public key. The moment an address transacts,
its public key is on a public ledger forever. Shor's algorithm recovers an
Ed25519 private key from its public key. There is no "upgrade your wallet" fix
for a key that is already published.

Nothing a program can deploy today changes Solana's consensus or its fee-payer
signature. What a program *can* do is make **authorisation** — the decision
about whether a price is real or a withdrawal is permitted — depend on a
primitive that stays safe: hashes.

Permafrost takes that narrow, honest slice and builds it end to end.

| What | Protected by | Quantum-safe |
|---|---|---|
| Price authorisation | Winternitz OTS, verified on-chain | **Yes** — hash-based |
| Vault PQ withdrawal, lockdown | Winternitz OTS, verified on-chain | **Yes** |
| Off-chain attestation | ML-DSA-65 (FIPS 204) | **Yes** |
| Transaction **fee payer** | Ed25519 | **No** |
| Vault hot path | Ed25519, capped in USD per day | **No, by design** |
| Validator consensus | Ed25519 | **No** — out of scope |

An attacker who breaks a relayer's fee-payer key can spend that relayer's SOL
and can censor by withholding. They **cannot** forge a price or move vault
funds: the signed message binds the program id, the account, the key position,
the amount, the destination and the next key, and none of that is reachable
from the relayer.

---

## 2. System map

```mermaid
flowchart LR
  CG["CoinGecko<br/>pro-api · 4 endpoints"]
  PUB["oracle-publisher<br/>fetch → check → sign → submit"]
  STORE[("publisher-state/<br/>pending · attestations")]
  API["HTTP API<br/>/feeds · /latest · /history<br/>/health · /scan · /rpc"]
  PROG["permafrost program<br/>7 instructions"]
  FEED[("Feed PDA × 5")]
  VLTA[("Vault PDA")]
  MAIN["mainnet RPC<br/>balances only"]
  P1["page / — scanner"]
  P2["page /oracle"]
  P3["page /vault"]
  WASM["pq-wasm<br/>sign · verify · derive"]

  CG -->|"price + liquidity"| PUB
  PUB -->|"write-ahead"| STORE
  STORE --> API
  PUB -->|"update_price · 1,185 B"| PROG
  PROG --> FEED
  FEED -->|"prices the daily cap"| PROG
  PROG --> VLTA

  P2 -->|"GET /latest"| API
  P2 -->|"getAccountInfo"| FEED
  P1 -->|"GET /scan"| API
  API -->|"batched token prices"| CG
  P1 -->|"POST /rpc"| API
  API --> MAIN
  P2 --> WASM
  P3 --> WASM
  P3 -->|"wallet signs, page submits"| PROG
```

| Component | Path | What it is |
|---|---|---|
| `pq-core` | `crates/pq-core/` | `no_std`, `forbid(unsafe_code)`. **Every signed byte layout, defined once.** Also the KDF, the price parser and the USD arithmetic. |
| `permafrost` | `programs/permafrost/` | The Anchor program. Verifies Winternitz signatures on-chain and owns both account types. |
| `oracle-publisher` | `services/oracle-publisher/` | Fetches, checks, signs, submits, and serves the attestations. Its own cargo workspace. |
| `pq-wasm` | `pq-wasm/` | The signer compiled to `wasm32-unknown-unknown`, so the browser produces byte-identical signatures. 126 KB, 58 KB gzipped. |
| `app` | `app/` | Next.js. Three pages, no server-side secrets. |
| gates | `gates/g2-mldsa`, `gates/g3-wasm` | Hold the non-Rust implementations to byte-equality with the Rust. |

**Five separate cargo workspaces**, deliberately — the root, the publisher,
`pq-wasm`, and one per gate. The publisher's `reqwest` and `tokio` must not
re-resolve the program's `Cargo.lock`, which pins three Solana crates to
wincode 0.5.x; if any drifts up, the IDL build fails with ~28 trait-bound
errors after a full compile, and the message does not name the cause.

The cost is that a setting in the root `Cargo.toml` says nothing about any of
the others. `overflow-checks = true` at the root was not in force for a single
line of the publisher until a self-audit noticed (`docs/threat-model.md` §6.2).
Each workspace needs its own copy.

---

## 3. The one idea: a key that signs once

![The one-time key chain](img/key-chain.svg)

A Winternitz one-time signature is built from hash chains. Signing reveals part
of the secret. **Two signatures from one key let anyone forge a third.** That
is not a caveat, it is the defining property, and the crate we use
(`solana-winternitz` 0.3.0, via its `hazmat` API) records no usage state at
all — its own documentation says enforcing one-use-per-key is the caller's job.

So the entire design is organised around one invariant:

> **The on-chain `seq` *is* the key position. There is no local counter
> anywhere that could drift out of step with the chain.**

The mechanism is a commitment chain. Every signed payload contains `next_key` —
the verifying key for position `seq + 1`. When the program accepts a signature
it stores that key and advances `seq`. The key that just signed is now dead on
chain, and only the next position can act.

### The six controls

| # | Control | Where it lives |
|---|---|---|
| **T1** | `seq` must equal the account's `seq`, exactly | `require_eq!(seq, feed.seq)` — rejects a replay before any signature work |
| **T2** | Each message commits to `next_key`; the program stores it on success | the signing key dies the moment its signature lands |
| **T3** | Write-ahead `{account, seq, payload, signature}` *before* broadcasting | publisher disk; browser `localStorage` |
| **T4** | On failure, rebroadcast the **identical** bytes with a fresh blockhash | the signature does not cover the blockhash, so this is safe |
| **T5** | Clear the pending record only after on-chain `seq` has moved past it | the publisher's finalise step |
| **T6** | Before signing, assert the derived key for `seq` equals the account's `current_key` | catches a wrong seed or stale config *before* it spends a position |

T6 is a refusal, not a warning. `signer.rs` returns `KeyMismatch` and nothing
irreversible has happened yet.

### Where the keys come from

No key is ever stored. Every key is a pure function of a seed, a domain and a
position.

```mermaid
flowchart LR
  SEED["32-byte master seed<br/>ORACLE_WOTS_SEED_HEX, or<br/>keccak256(RECOVERY-SEED ‖ entropy)"]
  DOM["domain<br/>feed_id, or vault label"]
  SEQ["seq<br/>the on-chain position"]
  EXP["expand()<br/>keccak256 in counter mode<br/>tag ‖ seed ‖ domain ‖ seq ‖ ctr"]
  MAT["846 bytes<br/>828 chain starts + 18-byte parameter P"]
  VK["verifying key<br/>41 B"]
  SIG["signature<br/>849 B"]
  SALT["derive_salt(seed, domain, seq, digest, trial)<br/>21 B"]

  SEED --> EXP
  DOM --> EXP
  SEQ --> EXP
  EXP --> MAT
  MAT --> VK
  MAT --> SIG
  SALT --> SIG
```

Two properties matter, and both are tested:

**Positions are independent.** No 32-byte block of position `n`'s material
reappears in position `n+1`. The signature scheme requires that chain starts are
never reused across keys, so "different" is not enough — they must not overlap
at all (`k2_each_position_gets_independent_material`).

**Signing is a pure function.** The scheme needs a salt whose checksum lands in
a target range, found by trial. Sampling it randomly would make a signature
unreproducible — and a process that died between signing and confirmation would
then have to sign position `seq` *again*, with a fresh salt, producing a second
distinct signature from a one-time key. So the salt is **derived** from
`(seed, domain, seq, digest, trial)` and the winning `trial` is recorded. Re-running
reproduces the identical bytes, which turns a retry into a rebroadcast.

> Reproducibility is a safety net, **not** a substitute for T3–T5. It protects a
> retry of the *same* payload. Only the pending record and the `seq` check stop a
> retry from becoming a *different* payload — a newer price at a spent position,
> which is the fatal case. If a payload must change, the position is abandoned,
> not re-signed. Abandoning costs one no-op update. Re-signing costs the key.

### The recovery phrase

A browser vault's keys come from 24 words. The words are BIP-39 — its wordlist
and its checksum — but the seed is **not** BIP-39's PBKDF2-SHA512 output. It is
`keccak256("PERMAFROST:RECOVERY-SEED:v1" ‖ entropy)`, so the project keeps one
hash family and the phrase cannot be mistaken for a working wallet seed
(`docs/decisions.md` D19). That derivation is frozen by a test: changing it would
strand every vault created before the change.

---

## 4. What actually gets signed

![One payload, two signatures](img/dual-signature.svg)

One canonical byte string per message. The Winternitz signature covers its
Keccak-256 digest; the ML-DSA-65 signature covers the payload itself. A browser
checking the attestation is therefore checking **the same bytes the chain
checked** — which is the only reason the off-chain check is worth anything.

### Why Keccak-256, everywhere

`solana-winternitz` verifies a caller-supplied 32-byte digest, and the scheme
itself is hash-based, so the digest should come from the same family.
`solana-keccak-hasher` resolves to the `sol_keccak256` syscall on-chain and to
`sha3` off-chain, so one line of code produces an identical digest in the
program, the publisher and the browser. **SHA-256 is not used anywhere in this
project**, and introducing it is a rule violation, not a preference.

### `PriceUpdate` — 181 bytes

![PriceUpdate byte layout](img/price-message.svg)

### `VaultAction` — 186 bytes

![VaultAction byte layout](img/vault-message.svg)

### Why each field is in there

| Field | What it stops |
|---|---|
| domain tag | A vault action being decoded as a price. The decoder refuses a wrong tag before reading anything else. |
| `program_id` | A signature being replayed against a different deployment. |
| `feed` / `vault` | A signature for one account authorising another. |
| `seq` | Replay, and — because it is the key position — a second signature at a spent position. |
| `action` | A withdrawal being replayed as a lockdown, or the reverse. `lockdown` signs amount 0 and a zeroed destination under its own discriminant. |
| `amount`, `destination` | A relayer redirecting a withdrawal. The digest is rebuilt from the destination account **that was submitted**, so swapping it produces a digest the signature does not cover. |
| `next_key` | The whole chain. Without it there is no commitment and no rotation. |

One consequence worth knowing when reading logs: a redirected withdrawal fails
with `InvalidSignature`, not `WrongDestination`. There is no separate equality
check — carrying the signed destination as another 32-byte argument purely to
compare it would cost transaction bytes the instruction does not have.

### Domain separation

| Tag | Covers |
|---|---|
| `PERMAFROST:PRICE:v1` | price updates (32 bytes, zero-padded, inside the message) |
| `PERMAFROST:VAULT:v1` | vault actions (32 bytes, zero-padded, inside the message) |
| `PERMAFROST:FEED-ID:v1` | `feed_id_from_label` (hashed, not embedded) |
| `PERMAFROST:WOTS-KDF:v1` | key material derivation |
| `PERMAFROST:WOTS-SALT:v1` | salt derivation |
| `PERMAFROST:RECOVERY-SEED:v1` | recovery phrase → seed |

Six tags, all Keccak, none able to collide with another.

---

## 5. The on-chain program

### Instructions

| Instruction | Accounts | Authorised by | Notes |
|---|---|---|---|
| `init_feed` | payer, feed, system | payer signature | Address derives from `key0`, so it cannot be front-run meaningfully |
| `update_price` | **feed only** | Winternitz signature | No signer. Any relayer may submit |
| `open_vault` | payer, vault, feed, system | payer signature | All policy is in the PDA seed |
| `deposit` | depositor, vault, system | depositor signature | Needs a CPI, unlike the withdrawals: the lamports leave a System-owned account |
| `withdraw_pq` | **vault + destination** | Winternitz signature | No oracle read. No signer |
| `withdraw_ed25519` | owner, vault, feed, destination | Ed25519 owner signature | Capped, and refuses a stale feed |
| `lockdown` | **vault only** | Winternitz signature | One-way |

`update_price`, `withdraw_pq` and `lockdown` take **no signer at all**. That is
correct and deliberate: the Winternitz signature is the authority, and it is
carried in the instruction data rather than in the transaction's signature
section. Authority moved out of the transaction and into the signed message, so
anyone can relay.

### Accounts

![Feed account layout](img/feed-account.svg)

![Vault account layout](img/vault-account.svg)

`VaultMode` is one byte: `0` Hybrid, `1` PqOnly. Borsh writes the declaration
index, and Anchor's IDL generator rejects explicit discriminants, so a test
pins the mapping instead — inserting a variant above `PqOnly` would renumber it
and could silently unlock a vault that had been locked down.

### Addresses bind policy

```mermaid
flowchart LR
  subgraph FEEDPDA["Feed PDA"]
    FA["keccak256(publisher_id ‖ feed_id ‖ key0)"] --> FB["seeds: the literal &quot;feed&quot;, then the hash"]
  end
  subgraph VAULTPDA["Vault PDA"]
    VA["keccak256(key0 ‖ owner_ed25519 ‖ feed ‖ daily_limit_usd_e6)"] --> VB["seeds: the literal &quot;vault&quot;, then the hash"]
  end
```

Both PDAs hash their **policy** into the address, and the reason is identical in
each case: a front-runner can only ever create a *different* account.

- Without `key0` in the feed seed, anyone could watch for a known
  `(publisher_id, feed_id)` pair and seize that address with a key they control.
- Without the full policy in the vault seed, anyone could occupy "your" vault
  address with a feed they run or a cap of zero.

The flip side, stated plainly: vault creation is permissionless, so anyone may
open a vault naming any `owner_ed25519` with a `key0` only they hold. **A vault
is yours only because you derived its address from a phrase you hold.**
Depositing into an address you did not derive is depositing into someone else's
vault. The page re-derives and re-checks before signing.

### The budget that shapes everything

![Transaction size budget](img/tx-budget.svg)

An 849-byte signature inside a 1,232-byte packet leaves very little room, and
**each extra account key costs 33 bytes**. That single fact explains the account
lists above: `update_price` reads the clock through `Clock::get()` — a syscall —
precisely so it needs no sysvar account, and `withdraw_pq` debits the vault PDA
directly rather than through a CPI, because the program owns it.

Adding an account does not fail at compile time. It fails at runtime, on a
packet that is 19 bytes too long.

![Compute unit budget](img/cu-budget.svg)

Compute, by contrast, was never the constraint. `plan.md` estimated 0.4–0.9M CU
and was high by roughly 20× — it assumed SHA-256 chains over every message byte
rather than the DKKW25 target-sum construction.

### Every refusal

| Error | Raised when |
|---|---|
| `InvalidSeq` | `seq` is not the account's next position — replay, or a stale client |
| `InvalidSignature` | Winternitz verification failed, **including** a redirected destination |
| `MalformedKeyOrSignature` | Stored key or supplied signature is not well-formed |
| `InvalidPrice` / `InvalidExpo` | price ≤ 0, or exponent outside `-18..=0` |
| `NonMonotonicPrice` | `publish_ts` did not advance |
| `FuturePrice` | `publish_ts` more than 30 s ahead of the chain clock |
| `InvalidSourceTs` | CoinGecko's timestamp is newer than the publisher's |
| `ZeroAmount` | zero withdrawal, zero deposit, or a hybrid vault with a zero cap |
| `WrongFeed` | the feed supplied is not the one the vault was opened against |
| `VaultLocked` | the vault is `PqOnly`; the Ed25519 path is permanently closed |
| `NotOwner` / `NoOwner` | the signer is not the hot key, or there is none |
| `DailyLimitExceeded` | the withdrawal's USD value exceeds what is left today |
| `StalePrice` | `publish_ts == 0`, or the price is older than 180 s |
| `RentFloor` | the withdrawal would drop the account below rent exemption |
| `MathOverflow` | checked arithmetic refused |
| `WrongDestination` | the hot path was asked to send somewhere other than the owner |

Two of these guard the same invariant from opposite ends. `seq` advances with
`checked_add`, not `saturating_add`: at `u64::MAX`, saturation would leave `seq`
unchanged, the `seq == account.seq` guard would match again, and a second
signature would be accepted at a spent position. That branch was confirmed
reachable by building the pre-fix program and watching the test pass against it
(`docs/threat-model.md` §6.1).

---

## 6. The oracle publisher

One process, one replica, always. **Two publishers sharing one Winternitz seed
would both sign at the on-chain `seq`**, and two signatures at one position let
anyone forge a third. That is the only unrecoverable mistake in the system, and
it is why the hosting runbook insists on exactly one replica with a persistent
volume.

### One pass, in order

```mermaid
sequenceDiagram
    autonumber
    participant S as publisher-state
    participant P as publisher
    participant C as CoinGecko
    participant R as devnet RPC

    P->>R: read the feed account
    R-->>P: seq, current_key, publish_ts, price
    P->>S: read pending record
    alt a record sits at this seq
        P->>R: rebroadcast the stored bytes, fresh blockhash
        Note right of P: signs nothing
    else the chain has moved past it
        P->>S: finalise as an attestation, clear
    end
    P->>C: price, plus liquidity when the feed has a floor
    C-->>P: decimal string, last_updated_at
    P->>P: sanity checks — staleness, floor, deviation
    P->>P: derive the key for seq, assert it equals current_key (T6)
    P->>P: sign — Winternitz over the digest, ML-DSA over the payload
    P->>S: write-ahead the pending record (T3)
    P->>R: sendTransaction update_price
    R-->>P: confirmed
    P->>S: finalise — attestation written, pending cleared (T5)
```

The order is the safety argument, so it is written out explicitly in
`publish.rs`. Reading the chain comes **first**, because every later decision
depends on the key position and on whether a pending record already landed.

### Resuming after a crash

```mermaid
stateDiagram-v2
    [*] --> Classify
    Classify --> Fresh: no pending record
    Classify --> Rebroadcast: pending seq equals chain seq
    Classify --> Recovered: chain has moved past it
    Classify --> Halted: pending seq is ahead of the chain
    Fresh --> Signed
    Signed --> Persisted
    Persisted --> Submitted
    Submitted --> Confirmed
    Submitted --> Unconfirmed: 45 s timeout
    Unconfirmed --> Rebroadcast: next pass
    Rebroadcast --> Confirmed
    Recovered --> [*]
    Confirmed --> [*]
    Halted --> [*]
    note right of Halted
      The record may belong to another
      seed or feed. Refuses to sign.
      One feed stalls; nothing forges.
    end note
```

A stuck pending signature is the failure this machine is built around, and the
trade is deliberate: **a stalled feed instead of a second signature.** The blast
radius is one feed, because `Halted` is per-feed. It is observable — a warning
on every pass naming the position, and `/health` turns that feed red within 180
seconds. The vault then refuses hot withdrawals with `StalePrice` while the PQ
path keeps working, so a stuck publisher can neither over-spend a cap nor lock
an owner out of their own funds. It is not externally triggerable: an attacker
cannot create a pending record.

### The checks before a signature is spent

A one-time key means a bad price cannot be retracted and re-signed at the same
position — the feed carries it until the next update. So these are the only
defence, and they are pure functions with no network, tested on their own.

| Check | Refusal |
|---|---|
| Source age ≤ 180 s | `Stale` |
| Source not ahead of the clock by > 30 s | `FutureSource` |
| Source timestamp newer than the last published | `NotNewer` |
| Liquidity ≥ the feed's floor | `ThinLiquidity` |
| Floor required but the endpoint reported nothing | `LiquidityUnknown` |
| Move within `max_deviation_pct`, **or** the same move seen on two consecutive reads | `UnconfirmedMove` |
| Exponent in `-18..=0`, price positive | `ExpoOutOfRange`, `NonPositivePrice` |

The publisher's source-age bound equals the *protocol's* staleness bound on
purpose. The program only checks `source_ts <= publish_ts`; it does not bound
`source_ts` itself. Publishing a five-minute-old price with a fresh `publish_ts`
would present stale data as current to anyone reading `publish_ts`, and the
publisher is the only place that gap can be closed.

All comparisons are exact integer arithmetic on `(mantissa, expo)` scaled
through `i128`. **No signed price ever passes through an `f64`.** The on-chain
endpoint returns decimal strings with as many as **45 significant digits**,
where an `f64` carries 15–17 — parsing through one would silently alter the
value that gets signed. `pq_core::parse_decimal_price` truncates, never rounds
up, to 9 significant digits:

| CoinGecko returned | Signed as `(mantissa, expo)` |
|---|---|
| `132.218473983229338…` | `(132218473, -6)` |
| `0.057459429732182516…` | `(574594297, -10)` |
| `0.011692994226337730…` | `(116929942, -10)` |

### The feeds

| Label | Endpoint | Liquidity floor | Deviation bound |
|---|---|---|---|
| SOL/USD | `/simple/price` | — | 25% |
| BTC/USD | `/simple/price` | — | 25% |
| SPCX/USD | `/onchain/.../token_price/{mint}` | $250,000 | 25% |
| ACT/USD | `/onchain/.../token_price/{mint}` | $250,000 | 40% |
| STONK/USD | `/onchain/.../token_price/{mint}` | $250,000 | 40% |

Three of the five are long-tail SPL tokens that no mainstream oracle prices.
The memecoins get a looser bound because they genuinely move more than 25% in a
minute; a tighter one would reject real data, and the two-consecutive-reads rule
still gates a single spike. Swapping a mint needs no code change — the feed set
is a TOML file.

### The HTTP API

The ML-DSA signature is 3,309 bytes and its verifying key is 1,952. Neither
fits in a transaction, so the attestation lives off chain. **Everything the
chain can hold is read from the chain**; a page that took its price from this
API instead would be trusting a server rather than a validator.

| Endpoint | Serves |
|---|---|
| `GET /feeds` | the publisher's ML-DSA key once, and every feed's address and config |
| `GET /feeds/{key}/latest` | the full attestation: payload, both signatures, the CoinGecko response that produced it |
| `GET /feeds/{key}/history` | newest first; omits signatures unless `full=true` |
| `GET /health` | per-feed age, measured against the program's own 180 s bound |
| `GET /scan` | batched CoinGecko prices and metadata for up to 60 mints |
| `POST /rpc` | a three-method allowlist onto mainnet, for the scanner |

![HTTP API response sizes](img/api-sizes.svg)

Signatures are 97% of those bytes, which is why history omits them by default.

### The RPC proxy, and the trap it avoids

The scanner needs mainnet balances. The obvious fix — put a keyed RPC URL in
`NEXT_PUBLIC_SCAN_RPC_URL` — is the wrong one: anything `NEXT_PUBLIC_*` is
**compiled into the client bundle** and served to every visitor. So the endpoint
lives on the publisher instead, with three bounds:

- **An allowlist, not a denylist.** `getBalance`,
  `getTokenAccountsByOwner`, `getMultipleAccounts`, and nothing else. The
  upstream request is *reconstructed* from parsed fields rather than forwarded,
  so an unknown field cannot ride along either.
- **Its own budget.** 120 upstream calls a minute, separate from the CoinGecko
  budget, refusing rather than queueing. Shared, a burst of scans could starve
  the publishing loop; queued, the loop would wait behind strangers.
- **The upstream URL never appears in a response.** `reqwest` puts the full URL
  in its error `Display`, so returning a transport error unmodified would
  publish the API key in a 502 body — to anyone who can make the upstream fail,
  which is anyone at all. A test asserts a planted secret is absent from the
  served body.

What this does not fix: one operator's quota is spent for all callers, so a
determined stranger can exhaust it and make the scanner fail for everyone. That
is the right trade for a public demo and the wrong one for anything with a bill
attached.

---

## 7. The vault

![Hybrid and PqOnly](img/vault-modes.svg)

Two keys, one balance, and a policy fixed at creation.

| | Ed25519 hot key | Winternitz key |
|---|---|---|
| Comes from | a normal wallet | 24 words, derived per position |
| Quantum-safe | **no** | yes |
| Limit | `daily_limit_usd_e6`, priced by the feed | none |
| Needs the oracle | **yes** — refuses a feed older than 180 s | **no** |
| Destination | must be the owner | any address, bound by the signature |
| Survives lockdown | no | yes |
| Transaction | 253 B, ~4,744 CU | 1,158 B, 38,404 CU |

The asymmetry is the design. The breakable key is the convenient one, and it is
the one with a ceiling. The unbreakable key is slower and bigger, and it is the
one that actually owns the funds.

**`withdraw_pq` reads no oracle at all.** If the publisher stops, or the feed
goes stale, or the price is wrong, the hash-based owner can still empty the
vault. The quantum-safe path must not be able to fail because an off-chain
service did.

### What a hot withdrawal costs

```
usd_e6 = ceil( lamports × price × 10^(expo+6) / 1e9 )
```

Checked `u128` throughout, and **rounded up**. Rounding down would let a stream
of tiny withdrawals each cost zero and drain the vault without ever touching the
cap. The widest intermediate is about 6e32, well inside `u128`.

A worked example, from the devnet run:

| | |
|---|---|
| Cap | $100.00 per day (`daily_limit_usd_e6 = 100_000_000`) |
| Feed | SOL/USD at `price = 6287`, `expo = -2` → $62.87 |
| Withdraw | 0.1 SOL = 100,000,000 lamports |
| Charged | `ceil(1e8 × 6287 × 10^4 / 1e9)` = **$6.287** |
| Left today | $93.713 |
| Then 10 SOL | `$628.70` requested against `$93.71` left → **`DailyLimitExceeded`** |

The window is `unix_ts.div_euclid(86_400)`, floored toward negative infinity so
a pre-epoch clock cannot land two different days in the same bucket and double
the allowance. It rolls over *before* charging, so the first withdrawal of a new
day is not refused by yesterday's spending.

### Lifecycle

```mermaid
flowchart LR
  OPEN{{"open_vault"}}

  subgraph H["mode = Hybrid  (0)"]
    H1["deposit"]
    H2["withdraw_ed25519<br/>capped in USD per day<br/>refuses a feed older than 180 s"]
    H3["withdraw_pq<br/>uncapped · reads no oracle"]
  end

  subgraph Q["mode = PqOnly  (1)"]
    Q1["deposit"]
    Q3["withdraw_pq<br/>uncapped · reads no oracle"]
  end

  OPEN -->|"with an owner and a non-zero cap"| H
  OPEN -->|"with no owner — starts locked"| Q
  H ==>|"lockdown · one Winternitz signature · irreversible"| Q
```

A vault opened with no owner starts locked: there is no hot path to cap. A vault
opened *with* an owner but a zero allowance is refused outright — it would look
like a working hybrid vault while failing every hot withdrawal.

### The refusals, proven on devnet

| Step | Result |
|---|---|
| `withdraw_ed25519` 0.1 SOL | charged $6.287 of $100 |
| `withdraw_ed25519` 10 SOL | refused — `DailyLimitExceeded` |
| `lockdown` | mode → `PqOnly`, seq 1 → 2 |
| `withdraw_ed25519` after | refused — `VaultLocked` |
| `withdraw_pq` after | **still works** — seq 2 → 3 |

The last two rows are the point of the whole design.

### Accepted, not fixed

Three self-inflicted cases are documented rather than guarded, because the guard
would cost transaction bytes that do not exist:

- `withdraw_pq` to the vault itself nets to zero while still spending a key
  position. It needs the owner's own signature.
- `lockdown` on an already-locked vault spends a position for no state change.
- A zero price surfaces as `MathOverflow` rather than a distinct error, because
  a new variant would change the IDL for a case the publisher cannot produce.

---

## 8. The browser

Three pages. Only one needs a wallet.

| Page | Needs a wallet | What it does |
|---|---|---|
| `/` — scanner | no | Prices every holding of any address through CoinGecko |
| `/oracle` | no | Verifies both signatures locally and compares them against the chain |
| `/vault` | **yes** | Creates, funds and spends a vault both ways |

### The vault page signs, but never sends a key

```mermaid
sequenceDiagram
    participant U as user
    participant P as page
    participant W as pq-wasm
    participant X as wallet extension
    participant R as devnet RPC

    U->>P: 24-word phrase (kept in localStorage)
    P->>W: recovery_phrase_to_seed
    P->>W: vault_key_at(seed, domain, 0)
    P->>W: vault_seed_hash → the vault address
    Note over P: re-derived every time, so the page<br/>never acts on an address it did not derive
    P->>W: sign_withdraw_sol_json(seed, …, seq, amount, destination)
    W-->>P: 849 B signature + next_key + digest
    P->>P: build the instruction, assert it fits 1,232 bytes
    P->>X: signTransaction(bytes)
    X-->>P: one Ed25519 fee-payer signature
    P->>R: sendTransaction, then poll for confirmation
```

The page calls `signTransaction`, **never** `signAndSendTransaction`. The wallet
only signs bytes; the page submits them — which keeps the 1,232-byte assertion
running against the bytes that actually reach the network.

The Winternitz signing happens in WASM built from the same Rust the publisher
uses, and `gates/g3-wasm` holds the two to byte-equality on the verifying key,
the next key, the digest, the signature, the message and the salt trial index.
Signing costs **1.7–3.2 ms** in a real browser — invisible next to the seconds
the transaction takes to confirm.

> **Demo-grade key storage.** The vault seed lives in `localStorage`. The UI
> says so plainly rather than implying custody-grade handling.

### The oracle page checks four things, and only one of them matters most

| Check | Done with |
|---|---|
| ML-DSA-65 signature | `@noble/post-quantum` — **not** our Rust |
| `publisher_id == keccak256(served ML-DSA key)` | `@noble/hashes` |
| Winternitz signature | our WASM, because no third-party library implements the scheme |
| **The signed payload matches the feed account on chain** | a direct `getAccountInfo` read |

Verifying a signature only proves the publisher signed *something*. Comparing
the signed bytes against the account proves the chain accepted **this exact
payload**. The payload decoder is written by hand here, from the definition in
`pq-core` — a third independent implementation, so a field that moves fails
`pq-core`'s round-trip test first and these loudly afterwards.

The identity check is the one an attacker would attack: serve your own ML-DSA
key, sign the same payload, and the signature check *passes*. The suite builds
exactly that forgery with a real generated keypair and asserts the identity
check is what rejects it — a corrupted key would have failed the signature check
too and proved nothing.

If the publisher is unreachable the page falls back to reading the feed accounts
straight off devnet, so prices and key positions still render.

### The scanner reads two clusters

```mermaid
sequenceDiagram
    participant B as browser
    participant A as publisher API
    participant M as mainnet RPC
    participant C as CoinGecko

    B->>A: POST /rpc — getBalance(owner)
    A->>M: forwarded, allowlisted method only
    M-->>B: lamports
    B->>A: POST /rpc — getTokenAccountsByOwner, both token programs
    Note over B,M: base64 with a 72-byte dataSlice, not jsonParsed
    M-->>B: mint at offset 0, amount at offset 64
    B->>A: POST /rpc — getMultipleAccounts for the mints
    M-->>B: decimals at offset 44
    B->>A: GET /scan?mints=… (60 at a time)
    A->>C: /onchain/networks/solana/tokens/multi/{mints}, 30 per request
    C-->>B: price, symbol, name
    B->>B: usdMicros — integer arithmetic, never a float
```

Balances come from **mainnet** while the program stays on **devnet**, because
CoinGecko prices mainnet mints and a devnet balance has no price to look up.

The obvious RPC call is the wrong one. `jsonParsed` is the natural choice and it
fails exactly where it matters: on a 2,421-account wallet the response exceeded
the RPC's size limit and returned *nothing at all*, while the 72-byte slice
returned every account. An SPL token account keeps its mint at offset 0 and its
amount at 64, and Token-2022 shares that layout before its extensions, so 72
bytes is the whole of what the scanner needs. `decimals` then comes from the
mint account rather than from CoinGecko — which has no answer at all for an
unpriced mint.

Three states are kept distinct, and the difference is not cosmetic:

| State | Means |
|---|---|
| priced | CoinGecko answered with a price |
| `none` | CoinGecko was asked and had no price |
| `not-attempted` | beyond the request cap — **nothing has asked yet** |

Calling the third "no price" would claim CoinGecko answered when it was never
consulted. An unpriced balance is not a zero balance.

---

## 9. Trust boundaries

```mermaid
flowchart TB
  subgraph TRUSTED["Trusted — compromise is visible, bounded, or both"]
    VAL["Solana validators<br/>consensus and execution"]
    PQC["pq-core layouts<br/>one definition, frozen by vectors"]
  end
  subgraph SEMI["Semi-trusted — can stop, cannot forge"]
    PUBL["the publisher<br/>holds the WOTS and ML-DSA seeds"]
    RELAY["the relayer / fee payer<br/>Ed25519, quantum-vulnerable"]
    HOST["the HTTP API<br/>serves attestations and proxies RPC"]
  end
  subgraph UNTRUSTED["Untrusted — verified, never believed"]
    CGK["CoinGecko responses"]
    RPCN["RPC endpoints"]
    USER["anything a browser is handed"]
  end

  CGK -->|"sanity checks, integer parsing"| PUBL
  PUBL -->|"signed payload"| VAL
  RELAY -->|"can censor, cannot forge"| VAL
  HOST -->|"attestation re-verified in the browser"| USER
  RPCN -->|"compared against signed bytes"| USER
  PQC --> PUBL
  PQC --> VAL
```

| Actor | Worst case |
|---|---|
| Publisher | Stops publishing. Feeds go stale, hot withdrawals are refused, the PQ path is unaffected. It cannot forge history: every update is signed and position-bound. |
| Relayer / fee payer | Spends its own SOL, or censors by withholding. Cannot forge a price or move vault funds. |
| CoinGecko | Returns a wrong or manipulated price. Mitigated by a liquidity floor, a deviation bound and the two-reads rule, and the liquidity is published on-chain so a consumer can judge for itself. **Mitigation, not elimination.** |
| RPC endpoint | Lies about account state. The browser compares against signed bytes, so a lie shows up as a mismatch rather than as a price. |
| A stranger | Exhausts the RPC proxy budget, making the scanner fail. Read-only, bounded per minute. |

The honest limitation, repeated because it is the one most easily implied away:
**every Solana transaction still needs an Ed25519 fee-payer signature.** The
*authorisation* is quantum-safe. The fee payer is not.

### Thin-pool manipulation

The vault's cap is priced from the feed, and a low-liquidity pool can be moved
cheaply. Three controls narrow it — a liquidity floor per feed, a deviation
check against the last published price, and liquidity published on-chain
alongside the price — and none of them eliminate it. A long-tail oracle that
claimed otherwise would be lying.

---

## 10. One definition per signed byte

```mermaid
flowchart TB
  PQC["crates/pq-core<br/>no_std · forbid(unsafe_code)"]
  PROG["programs/permafrost<br/>verifier"]
  PUBL["services/oracle-publisher<br/>signer"]
  WASM["pq-wasm → the browser<br/>signer"]
  G2["gates/g2-mldsa<br/>Rust ML-DSA vs @noble/post-quantum"]
  G3["gates/g3-wasm<br/>wasm32 vs native Winternitz"]
  VEC["tests/interop_vectors.rs<br/>frozen vectors in the workspace"]

  PQC --> PROG
  PQC --> PUBL
  PQC --> WASM
  PQC --> VEC
  WASM -.->|"byte-equality"| G3
  PUBL -.->|"byte-equality"| G2
```

A signer/verifier mismatch is unfixable at runtime: the signature is already
public and the position is already spent. So the layouts live in exactly one
place and three implementations consume them.

The two gates sit **outside** the cargo workspace, so their dependencies cannot
re-resolve the program's `Cargo.lock`. `interop_vectors.rs` then freezes their
key vectors — the canonical `PriceUpdate` encoding and `publisher_id` — inside
the workspace, where every build sees them. Change a signed layout and that test
fails first; run the gates next.

| Gate | Checks | Holds |
|---|---|---|
| G2 | 13 | Rust `ml-dsa` 0.1.2 ≡ `@noble/post-quantum` 0.8.0 on a real 181-byte payload, both directions, deterministic bytes identical |
| G3 | 16 | wasm32 ≡ native on verifying key, next key, digest, signature, message and salt trial. The gate's own `g3_bg.wasm` is 39 KB |

One finding worth carrying: noble signs **hedged by default**, and
`{ extraEntropy: false }` is required to reproduce Rust's bytes. Both modes
verify in both languages.

---

## 11. Every number in one place

### Primitive sizes

| | Bytes |
|---|---|
| Winternitz verifying key | 41 |
| Winternitz signature | 849 |
| Digest consumed | 32 |
| Derived material per position | 846 (828 chain starts + 18-byte parameter) |
| Salt carried in a signature | 21 |
| ML-DSA-65 verifying key | 1,952 |
| ML-DSA-65 signature | 3,309 |
| ML-DSA-65 seed / expanded secret | 32 / 4,032 |
| `PriceUpdate` canonical message | **181** |
| `VaultAction` canonical message | **186** |
| `Feed` account | 166 |
| `Vault` account | 147 |

### Compute and wire

| Instruction | Data | Transaction | CU |
|---|---|---|---|
| `update_price` | 942 B | 1,185 B with ComputeBudget | **37,818** (devnet) |
| `withdraw_pq` | 914 B | 1,158 B from the browser | **38,404** |
| `lockdown` | 906 B | 1,109 B | 37,454 |
| `withdraw_ed25519` | — | 253 B | 4,744 |
| `open_vault` | — | 358 B | 11,418 |
| `deposit` | — | 252 B | 4,456 |
| `init_feed` | — | 349 B | — |
| Winternitz verification alone | — | — | 34,319 |
| Reject before verifying | — | — | 3,504 |

Limits: **1,232 bytes** per packet, 200,000 CU per instruction by default,
1,400,000 CU per transaction. Each extra account key costs **33 bytes**.

### Protocol constants

| Constant | Value | Why |
|---|---|---|
| `MAX_STALENESS_SECS` | 180 | Oldest a feed may be and still authorise a hot withdrawal |
| `MAX_FUTURE_SKEW_SECS` | 30 | How far ahead of the chain clock a publisher timestamp may be |
| `EXPO_MIN` / `EXPO_MAX` | −18 / 0 | Inclusive exponent bounds |
| `MAX_TRIALS` (salt search) | 4,096 | Worst observed in a browser: 717 — 5.7× headroom |
| Confirmation timeout / poll | 45 s / 1.5 s | Giving up is safe; the pending record survives |
| CoinGecko timeout / attempts | 10 s / 3 | |
| Mints per `/scan` | 60 | 30 per upstream CoinGecko request |
| RPC proxy budget | 120 calls/min | Separate from the CoinGecko budget |

### Timings and costs

| | |
|---|---|
| End-to-end publish (fetch → `confirmed`) | 2.8–3.6 s |
| WASM signing in a real browser | 1.7–3.2 ms (median run: 2.64 ms mean) |
| `pq_wasm_bg.wasm` served to the browser | 126 KB (58 KB gzipped), 12 exports |
| Fee per price update | 0.000005 SOL |
| Creating five feeds | 0.0038 SOL |

---

## 12. What proves it works

| Suite | Count | Needs |
|---|---|---|
| `cargo test --workspace` | 63 | nothing |
| `cd services/oracle-publisher && cargo test` | 91 | nothing |
| `./gates/g2-mldsa/run.sh` | 13 | node |
| `./gates/g3-wasm/run.sh` | 16 | node, `wasm-pack` |
| `npm run verify:live` | 57 | live RPC + live API |
| `npm run verify:scan` | 48 | live API |
| `npm run verify:vault` | 72 | devnet fee payer |

**154 Rust tests plus 177 live checks.** The publisher is its own workspace
root, so `cargo test --workspace` at the repo root does **not** reach it — for a
while the docs claimed 61 tests for a project that had 143.

### The tests that are the design

| Test | Proves |
|---|---|
| F3 | A landed update cannot be replayed |
| F4 | A spent key cannot authorise the next position |
| F8 | The transaction fits 1,232 bytes |
| F9 | `seq` at `u64::MAX` is refused, leaving position, price and key unchanged |
| V2 | A signature is bound to its amount, its destination *and* its position — three separate refusals |
| V3 | The USD cap holds within a day and resets on the next |
| V4 | A stale feed cannot authorise a withdrawal, and a substituted feed is refused |
| V6 | Lockdown disables Ed25519 but not the PQ path, and no action replays as another |
| V8 | One lamport still costs the daily allowance something |
| `k2` | No 32-byte block of key material is shared between positions |
| `s2` | Signing is byte-identical when repeated |

Three habits are load-bearing here, each learned from a failure:

- **A negative test must name the error it expects.** An earlier revision
  asserted only `is_err()`, and a test "passed" while actually failing on an
  unrelated error — it would have kept passing with signature verification
  entirely broken.
- **LiteSVM tests run against the compiled `.so`.** `cargo test` after editing
  the program and before `anchor build` is not a test of what you just wrote.
- **A check that re-derives what it is checking proves nothing.** That is why
  `exposure.ts`, `vaultFlow.ts` and the attestation decoder live in libraries the
  verification scripts call, rather than inside page components.

### Simulating a signature you can only use once

A one-time key cannot be spent twice, so negative cases could not be re-run if
they were submitted. `verify:vault` uses `simulateTransaction` throughout: the
key survives, every refusal can be asserted by its specific error code, and the
suite is repeatable. The real submissions that prove the browser path end to end
are recorded separately, with their devnet signatures, in
`docs/measurements.md`.

---

## Appendix — where everything lives

```
crates/pq-core/            every signed layout, the KDF, price parsing, USD math
  src/lib.rs               PriceUpdate, VaultAction, PDA seed hashes, usd_e6_for_lamports
  src/kdf.rs               derive_wots_material, derive_salt, recovery seed
  src/price.rs             decimal string → (mantissa, expo), never through f64
  tests/interop_vectors.rs frozen cross-language vectors

programs/permafrost/
  src/instructions/        one file per instruction
  src/state/               Feed, Vault, VaultMode, day_of
  tests/test_feed.rs       F1-F9
  tests/test_vault.rs      V1-V10

services/oracle-publisher/
  src/publish.rs           one pass, in the order that is the safety argument
  src/signer.rs            key derivation, T6, both signatures
  src/sanity.rs            the pure checks
  src/state.rs             write-ahead records and attestations
  src/api.rs               the HTTP surface, including /rpc and /scan
  feeds.toml               the feed set

pq-wasm/                   the signer for the browser, + the native-parity gate
app/src/lib/               chain reads, attestation verification, vault flow
gates/                     ML-DSA and WASM byte-equality gates
docs/                      decisions, measurements, threat model, this file
```

| Read next | For |
|---|---|
| [`decisions.md`](decisions.md) | Why each of these choices, and the nine `plan.md` assumptions measurement disproved |
| [`measurements.md`](measurements.md) | Every number above, and the command that produced it |
| [`threat-model.md`](threat-model.md) | T1–T6 in full, and the self-audit that found two real defects |
| [`user-guide.md`](user-guide.md) | The same system from a first-time visitor's side |
| [`coingecko-notes.md`](coingecko-notes.md) | What the endpoints actually return, including the 45-digit price |
