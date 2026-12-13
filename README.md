# Permafrost

A quantum-safe path from price to custody on Solana: a dual-signed CoinGecko
price oracle whose authorisation is verified on-chain with hash-based
signatures, and a migration vault where the quantum-vulnerable Ed25519 key is a
USD-capped hot path.

> **Status: in development** for the Long Tail CoinGecko hackathon on Solana.
> Devnet only. The cryptography libraries used here are unaudited. Not for
> production funds.
>
> Program: [`D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD`](https://explorer.solana.com/address/D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD?cluster=devnet)
> on devnet, IDL published on-chain.

## Live

<https://app-sigma-two-34.vercel.app> — all three pages work for anyone, at
any time. Nothing depends on a machine of mine being awake.

First visit? `docs/user-guide.md` walks through all three screens in five
minutes, and says which ones need a wallet (only one does).

The vault page reads devnet directly. The oracle and scanner pages read the
publisher's API, which runs as a hosted service with a persistent volume and
exactly one replica — one replica because two signing loops on one seed would
both sign at the on-chain `seq`, and two signatures from one Winternitz key let
anyone forge a third. See `docs/hosting.md`.

The oracle page also degrades rather than breaking: if the publisher is
unreachable it falls back to reading the feed accounts straight off devnet, so
prices and key positions still render. See `docs/submission.md`.

## Three minutes

```sh
cp .env.example .env     # CoinGecko key, devnet RPC, two 32-byte seeds
./scripts/demo.sh
```

That builds the publisher, starts the signing loop, the attestation API and the
frontend, waits until every feed is inside the staleness bound the program
itself enforces, and prints the URLs. Ctrl-C stops what it started. Anything
already running is reused rather than duplicated — two publishers sharing one
Winternitz seed would sign twice at the same key position, which is the only
unrecoverable mistake here.

Then, in order:

1. **`/oracle`** — pick a feed; the checks run as it loads. Both signatures
   are verified in the browser: the ML-DSA-65 attestation, and the Winternitz
   signature the program verified on-chain, by WASM built from the same Rust.
   `seq` advances by one each round; that is a one-time key being retired.
2. **`/`** — paste any wallet. Every token priced through CoinGecko and totalled
   in integers: what a quantum attack on Ed25519 would be worth against that
   address today.
3. **`/vault`** — create one, keep the 24 words, deposit, then spend the same
   SOL two ways: the Ed25519 hot key under its USD-per-day cap, and a Winternitz
   signature derived from the phrase. Lock down makes the vault PQ-only, and it
   is one-way.

## Why

Every Solana address *is* an Ed25519 public key, so every wallet's public key is
exposed from the day it first transacts. Shor's algorithm breaks Ed25519.
Permafrost addresses the part of that problem a contract actually can:

1. **Oracle** — CoinGecko prices, including long-tail SPL tokens that mainstream
   oracles don't cover, signed with a Winternitz one-time signature that is
   verified *on-chain*, plus an ML-DSA (FIPS 204) attestation for off-chain
   consumers. The signing key rotates on every update.
2. **Vault** — the Ed25519 hot key can only move a capped USD amount per day,
   priced by that oracle. The hash-based key is uncapped and can flip the vault
   to PQ-only at any time.
3. **Scanner** — paste a wallet, see the USD value currently secured only by
   Ed25519, then migrate.

## Honest limitations

- Every Solana transaction still needs an Ed25519 **fee payer** signature. Our
  *authorisation* is quantum-safe; the fee payer is not. An attacker who breaks
  a relayer's key can spend that relayer's SOL but cannot forge a price or move
  vault funds, because the signed message binds amount, destination and the next
  key.
- Validator consensus uses Ed25519. Out of scope.
- The scanner reads balances from **mainnet**, because that is where the prices
  it needs exist; the program, the feeds and the vaults are on **devnet**. The
  footer on each page says which.
- The vault's **fee payer** is the browser wallet, so opening, depositing and
  even a quantum-safe withdrawal all need an Ed25519 signature to pay for the
  packet. That is the first limitation above, in practice.
- The recovery phrase is stored in the browser encrypted under a password. That
  is a convenience, not a backup: clearing site data takes it with it, and the
  24 words are the only copy that survives.
- The Winternitz implementation is **unaudited**, by its own README.

## Measured properties

| Property | Value |
|---|---|
| On-chain verification cost | **34,319 CU** (~2.5% of a transaction's 1.4 M-CU ceiling) |
| Signature | 849 bytes |
| Verifying key | 41 bytes |
| `update_price` transaction | 1,185 / 1,232 bytes |
| Signatures per key | 1 (key rotates every update) |
| ML-DSA-65 Rust ↔ browser | byte-identical; 13/13 interop checks |
| Browser WOTS signer | 126 KB wasm (58 KB gzipped), **1.7-3.2 ms** to sign in Chromium over five runs, byte-identical to native |
| Live on devnet | 5 feeds signed and updated; 37,818 CU per update |

How the whole protocol works, in diagrams: [`docs/architecture.md`](docs/architecture.md).
Full numbers and how to reproduce them: [`docs/measurements.md`](docs/measurements.md).
The engineering decisions behind them: [`docs/decisions.md`](docs/decisions.md).
The hackathon write-up, including how each CoinGecko endpoint is used:
[`docs/submission.md`](docs/submission.md).

## Layout

```
crates/pq-core/        Canonical signed byte layouts. Single source of truth.
programs/permafrost/   Anchor program: feed + vault, on-chain WOTS verification
services/              Oracle publisher (CoinGecko → sign → submit)
app/                   Next.js frontend: scanner, oracle, vault
gates/                 Cross-language conformance gates (g2-mldsa, g3-wasm)
docs/                  Architecture, decisions, measurements, threat model
```

## Build

Requires Anchor **1.2.2** (`avm install 1.2.2 && avm use 1.2.2`). Anchor 0.31.x
cannot build this project — see [`docs/decisions.md`](docs/decisions.md) D7.

```sh
anchor build
cargo test -p pq-core
cargo test -p permafrost --test test_feed -- --nocapture
```

## Prior art and credits

- [`solana-winternitz`](https://github.com/blueshift-gg/solana-winternitz) by
  L0STE / Blueshift — the on-chain Winternitz implementation, MIT. Based on
  [DKKW25](https://eprint.iacr.org/2025/055) and
  [hash-sig](https://github.com/b-wagn/hash-sig).
- [`solana-xmss`](https://github.com/blueshift-gg/solana-xmss) — the many-time
  variant, and the direction of our roadmap.
- The original Solana Winternitz Vault work that made this idea visible.
- `@noble/post-quantum` and RustCrypto `ml-dsa` for the ML-DSA attestation path.
- Price data from the [CoinGecko API](https://www.coingecko.com/en/api).

## Licence

MIT.
