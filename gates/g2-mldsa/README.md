# Gate G2 — ML-DSA-65 interop, Rust ↔ browser

The oracle's ML-DSA attestation is only useful if the browser can check it. Rust
signs with RustCrypto [`ml-dsa`] and the frontend verifies with
[`@noble/post-quantum`]; two independent implementations of FIPS 204 that have
never been compared in this project. This gate compares them.

```sh
./gates/g2-mldsa/run.sh
```

The message signed is a real `pq_core::PriceUpdate::canonical_bytes()` (181 B),
not a toy string, so the gate exercises the bytes the system actually signs.

## What it checks

| | Property |
|---|---|
| T1 | The same 32-byte seed yields the same public key in both languages |
| T2 | noble verifies a signature produced by Rust — the direction the browser needs |
| T3 | In deterministic mode the two signatures are **byte-identical** |
| T4 | `keccak256(pubkey)` agrees, so `publisher_id` matches on both sides |
| T5 | noble's *default* mode is hedged: it differs from Rust's, and still verifies |
| T6 | A flipped bit in the message, or in the signature, is rejected |
| T7 | `getPublicKey(secretKey)` round-trips |
| T8–T9 | Rust verifies noble's signatures, deterministic **and** hedged |
| T10 | Rust rejects a tampered noble signature |

## The one trap

`@noble/post-quantum` **signs hedged by default** — it draws 32 fresh random
bytes per signature. RustCrypto's `sign_deterministic` uses zero randomness.
Both are FIPS 204 compliant and each verifies the other, but the bytes differ,
so anything comparing signatures for equality must pin the mode:

```js
ml_dsa65.sign(msg, secretKey, { extraEntropy: false })   // matches Rust
```

Hedged signing is the safer default in general and we do not need ML-DSA
signatures to be reproducible — that requirement applies to the *Winternitz*
path, where re-signing at a spent position is fatal. The gate pins the mode only
so T3 can assert byte-equality and catch an encoding drift that
verify-only testing would hide.

## Why this crate is its own workspace

`rust/Cargo.toml` declares an empty `[workspace]`, so it resolves its own
`Cargo.lock`. The program's lockfile pins three solana crates to wincode 0.5.x
(see `../../CLAUDE.md`); keeping this gate separate means adding `ml-dsa` here
cannot disturb that.

[`ml-dsa`]: https://crates.io/crates/ml-dsa
[`@noble/post-quantum`]: https://github.com/paulmillr/noble-post-quantum
