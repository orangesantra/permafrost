# Threat model

Scope: the on-chain program, the oracle publisher, and the browser signer.
Devnet, demo-grade. The Winternitz implementation is unaudited by its own README.

---

## 1. What is and is not quantum-safe

| Element | Protected by | Quantum-safe? |
|---|---|---|
| Price authorisation | Winternitz OTS, verified on-chain | **Yes** (hash-based) |
| Vault PQ withdrawal / lockdown | Winternitz OTS, verified on-chain | **Yes** |
| Off-chain attestation | ML-DSA-65 (FIPS 204) | **Yes** |
| Transaction **fee payer** | Ed25519 | **No** |
| Vault hot path | Ed25519, USD-capped per day | **No, by design** |
| Validator consensus | Ed25519 | **No** (out of scope) |

Every Solana transaction needs an Ed25519 fee-payer signature, so a relayer's
key is always quantum-vulnerable. The consequence is bounded: an attacker who
breaks a relayer can spend that relayer's SOL and can censor by withholding, but
**cannot** forge a price or move vault funds, because the Winternitz-signed
message binds the program id, the account, the position, the amount, the
destination and the next key. Breaking the relayer does not help forge any of it.

State this limitation out loud rather than implying end-to-end quantum safety.

---

## 2. The dominant risk: one-time key reuse

A Winternitz key signs **exactly one** message. Two signatures from the same key
let anyone forge a third. This is the project's most dangerous failure mode, and
it is a *liveness-pressure* bug: it is most likely to happen precisely when a
transaction fails and something retries.

`hazmat::SecretKey` — which we use, because the crate's file-backed `SigningKey`
does not fit a browser or an on-chain-`seq`-driven publisher — **records no
usage state at all**. The crate's own documentation says the caller must enforce
one attempt per leaf. So these controls are mandatory, not defence in depth:

| # | Control | Where |
|---|---|---|
| T1 | On-chain `seq` *is* the key position; there is no local counter to drift | `update_price` requires `seq == feed.seq` |
| T2 | Each signed message commits to `next_key`; the program stores it on success | the signing key is dead the moment its signature lands |
| T3 | Write-ahead: persist `{account, seq, payload, signature}` before broadcasting | publisher disk; browser localStorage |
| T4 | On failure, **rebroadcast the identical signed payload** with a fresh blockhash — never re-sign | the signature does not cover the blockhash, so this is safe |
| T5 | Clear the pending record only after on-chain `seq` has moved past it | publisher finalise step |
| T6 | Before signing, assert the locally derived key for `seq` equals the on-chain `current_key` | catches a wrong seed or a stale config before it spends a position |

### Reproducible signing: a safety net, not a substitute

Signing is a pure function of `(seed, feed_id, seq, digest, trial)` — salts are
derived, not sampled (`pq_core::derive_salt`). Re-running produces a
byte-identical signature (`s2_signing_is_byte_identical_when_repeated`), so a
process that dies between signing and confirmation can rebuild the exact same
signature rather than depending on the pending file having been flushed.

**This does not remove T3-T5.** The fatal sequence it cannot prevent is:

1. sign price A at position 5, broadcast fails;
2. on restart, fetch a *fresh* price B and sign position 5 again;
3. two signatures from one one-time key are now public — anyone can forge a third.

Reproducibility protects a retry of the *same* payload. Only the pending record
plus the `seq` check stop a retry from becoming a *different* payload. T3-T5
remain mandatory.

**The rule that must never be broken: a given position signs one and only one
distinct message.** If a payload needs to change (a newer price, a corrected
amount), the position must be abandoned, not re-signed. Abandoning costs an
on-chain no-op update; re-signing costs the key.

Tested by `f4_spent_key_cannot_sign_the_next_position` (on-chain rejection),
`s4_a_position_cannot_verify_another_positions_signature` (key isolation), and
`k2_each_position_gets_independent_material` (no shared chain starts).

---

## 3. Program-level checks

| Risk | Control | Test |
|---|---|---|
| Replay of a landed update | `seq` must equal `feed.seq` | F3 |
| Forged price with a valid signature | digest covers every field, rebuilt on-chain from `pq-core` | F2 |
| Signature valid for a different feed or program | program id and feed address are inside the digest | — |
| Signature replayed across message types | distinct domain tags (`PERMAFROST:PRICE:v1` / `:VAULT:v1`) | — |
| Vault action replayed as a different action | `action` discriminant is inside the digest | V2 |
| Look-alike feed account substituted | `Account<'info, Feed>` checks owner program and discriminator | V4 |
| Front-run `init_feed` to seize an address | `key0` is inside the PDA seed, so a front-runner gets a different address | F7 |
| Front-run `open_vault` with a weaker policy | all policy fields are inside the PDA seed | V9 |
| Stale price authorising a hot withdrawal | `now - publish_ts <= MAX_STALENESS_SECS` | V4 |
| Backdated or future-dated price | `publish_ts` strictly increasing, and `<= now + MAX_FUTURE_SKEW_SECS` | F5 |
| Oracle outage freezing funds | `withdraw_pq` reads no oracle, so the PQ path stays live | V1 |
| USD cap evaded by rounding | USD is rounded **up**, in `u128` checked math | V8 |
| Vault drained below rent exemption | rent floor check | V7 |

---

## 4. Economic and data risks

- **Thin-pool price manipulation on long-tail tokens.** A low-liquidity pool can
  be moved cheaply, and the vault's USD cap is priced from it. Controls: a
  liquidity floor per feed, a deviation check against the previous published
  price, and publishing liquidity on-chain so a consumer can judge for itself.
  This is mitigation, not elimination — say so.
- **Publisher is a single point of failure.** It cannot forge history (every
  update is signed and position-bound) but it can stop publishing, which
  eventually makes the hot path unusable via the staleness check. The PQ path is
  unaffected by design.
- **Demo-grade key storage.** The browser keeps the vault seed in localStorage.
  The UI must say this plainly rather than implying custody-grade handling.

---

## 5. Open items

- [ ] Self-audit pass over signer checks, PDA seeds and lamport math (Day 4)
- [ ] Denial of service via a stuck pending signature in the publisher
- [ ] ML-DSA public key binding: confirm `publisher_id == keccak(mldsa_pubkey)` end to end
- [ ] Behaviour when a feed is initialised but never updated (price 0, `publish_ts` 0)
