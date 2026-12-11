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

- [x] Self-audit pass over signer checks, PDA seeds and lamport math — §6
- [x] Denial of service via a stuck pending signature in the publisher — §6.3
- [x] ML-DSA public key binding: confirm `publisher_id == keccak(mldsa_pubkey)` end to end — §6.4
- [x] Behaviour when a feed is initialised but never updated (price 0, `publish_ts` 0) — §6.5

---

## 6. Self-audit, 2026-12-11

Every handler read against the four things `CLAUDE.md` says to review yourself:
signer checks, PDA seeds and bumps, lamport arithmetic, and anything touching
key positions. Two real defects, both in the same invariant, both now fixed.

### 6.1 `update_price` could re-open a spent key position

`feed.seq = seq.saturating_add(1)` — against `checked_add` in the two vault
handlers. At `u64::MAX` saturation leaves `seq` unchanged, so the `seq ==
feed.seq` guard matches again and the position accepts a second update.

This was not a style point. Built against the pre-fix program, a signed update
at `u64::MAX` **succeeded**: `tests/test_feed.rs` f9 ran green on the old
binary, which is how the branch was confirmed reachable rather than argued
about. The publisher derives its key from the position, so a stuck `seq` means
the next signature is made with a key that has already signed — two signatures
under one Winternitz key, which is the one thing this design exists to prevent.

Fixed to `checked_add(1).ok_or(MathOverflow)`. f9 now asserts the refusal, and
that the position, the price and the key are all unchanged afterwards. The
position is unreachable in any real run; the fix costs nothing and the
invariant is absolute.

### 6.2 The publisher had no overflow checks in release at all

The root workspace sets `overflow-checks = true`. The publisher is a *separate*
workspace root -- deliberately, to keep its dependencies out of the program's
`Cargo.lock` -- and a separate root does not inherit profiles. It had no
`[profile.release]`, so `CLAUDE.md` rule 6 was not in force for a single line of
it. `seq + 1` on a key position appeared twice in `signer.rs`.

In practice the publisher has only ever been run from `target/debug`, where the
checks are on by default, so nothing was ever at risk. A release build is the
one you would deploy.

Fixed by adding the profile (confirmed: `-C overflow-checks=on` now reaches all
71 crates in a verbose release build) and by making both key-position
increments `checked_add` with a `PositionExhausted` error, so they are correct
whatever the profile says.

The general lesson is worth more than the instance: **a setting in the root
`Cargo.toml` says nothing about the publisher or the gates.** Each is its own
workspace, and each needs its own copy.

### 6.3 A stuck pending signature stalls one feed and cannot forge one

The retry path is correct: `classify` compares the pending record's position
with the chain's and only ever rebroadcasts the stored payload, re-signing
nothing. If a transaction never lands, that feed retries the same bytes forever
and never advances. That is the right trade — a stalled feed instead of a second
signature — and the blast radius is one feed, because `Halted` is per-feed on
purpose.

It is observable: `warn!` on every pass naming the position, and `/health`
turns that feed red within `MAX_STALENESS_SECS` because the age check fails.
The vault then refuses hot withdrawals with `StalePrice` while the PQ path keeps
working, so a stuck publisher can neither over-spend a cap nor lock an owner out
of their own funds.

Not externally triggerable: an attacker cannot create a pending record. It takes
the relayer running out of SOL or a sustained RPC outage, which is an
operational failure, not an attack.

`chain.rs` h5 now pins the property the whole design rests on — two retries of
one record produce byte-identical instruction data and differ only in the
blockhash, and the signature broadcast is the stored one.

### 6.4 The ML-DSA binding holds, and its failure branch is now tested

`publisher_id` is `keccak256` of the publisher's ML-DSA key, asserted on the
publisher side by `signer.rs` w6, and the page recomputes it from the key it was
*served* and compares against the feed account.

The branch that catches a mismatch had no test. It is the branch that matters:
an attacker who serves their own ML-DSA key and signs the same payload produces
an attestation whose ML-DSA check *passes*. `verify-live.mts` now builds exactly
that with a real generated keypair, and asserts the forgery is convincing
(`mldsa` passes) before asserting the identity check is what rejects it. A
corrupted key would have failed the signature check too and proved nothing.

Also pinned: an unreadable feed account reports as unknown rather than as a
mismatch, so an RPC failure never reads as an accusation.

### 6.5 A feed that was never updated cannot price a cap

`init_feed` leaves `price` and `publish_ts` at zero. The guard is
`publish_ts > 0 && age <= MAX_STALENESS_SECS`, and only the age clause had a
test. With `publish_ts` at 0 and a clock near the epoch, `now - 0` is *inside*
the bound, so the age clause does not fire and `publish_ts > 0` is the only
thing refusing the withdrawal. `test_vault.rs` v4 now covers it, and asserts the
clock is small first — otherwise a pass would prove nothing about the clause the
test exists for. `pq-core` independently rejects a non-positive price.

### 6.6 Checked and found sound

- **Signer checks.** `withdraw_ed25519` requires `owner` to sign, to equal
  `vault.owner_ed25519`, and the destination to be that same owner, so a stolen
  key cannot sweep elsewhere. `deposit` requires the depositor to sign.
  `withdraw_pq` and `lockdown` take no signer at all, correctly: the Winternitz
  signature is the authority, and the digest covers the program, the vault, the
  position, the amount and the destination.
- **PDA seeds and bumps.** Both PDAs bind their policy into the address.
  `vault` commits to `key0`, owner, feed and daily limit, so nobody can occupy
  your address with a weaker cap; `feed` commits to publisher, feed id and first
  key. Both use Anchor's canonical `bump` and store it.
- **Account substitution.** `feed` is typed `Account<Feed>` everywhere it is
  read, and `withdraw_ed25519` additionally checks `feed.key() == vault.feed`,
  so a cheap attacker-run feed cannot price the cap.
- **Lamport arithmetic.** Every debit is `checked_sub` against a
  `Rent::minimum_balance` floor, so no path can delete the account and take the
  key chain with it. USD conversion is `u128` throughout and rounds up.
- **Replay across actions.** `Lockdown` signs amount 0 and a zeroed destination
  under its own action discriminant, so neither message can be replayed as the
  other. `test_vault.rs` v6 covers it.
- **The other four `saturating_` uses** are each correct: clamping an age or a
  remaining allowance to zero is the safe direction, and the write paths already
  enforce the relations that would otherwise underflow.

### 6.7 Accepted, not fixed

- `withdraw_pq` with `destination` set to the vault itself nets to zero while
  still spending a key position. It needs the owner's own signature, so it is
  self-inflicted, and checking it would cost account-budget slack the
  transaction does not have.
- `lockdown` on an already-locked vault spends a position for no state change.
  Same reasoning.
- A zero price reaches the caller as `MathOverflow`, because
  `usd_e6_for_lamports`'s `InvalidPrice` is mapped onto it. Safe but misleading
  in a log; a distinct variant would change the IDL for a case the publisher
  cannot produce.
- Vault creation is permissionless, so anyone can open a vault naming any
  `owner_ed25519` with a `key0` only they hold. A vault is yours only because
  you derived its address from a phrase you hold, which is what the page does
  and what `vaultFlow.ts` re-checks before signing. Depositing into an address
  you did not derive is depositing into someone else's vault.

### 6.8 A process finding

LiteSVM tests run against the compiled `.so` through `include_bytes!`, so a
change to program source does nothing until `anchor build` has run. f9 passed
against the old binary for exactly this reason, which is the same trap
`CLAUDE.md` documents for `cargo build-sbf` leaving a stale artifact in place.
`cargo test` after editing the program and before rebuilding it is not a test of
what you just wrote.

## 7. The RPC proxy, added 2026-12-12

The scanner reads mainnet balances, because CoinGecko prices mainnet mints and a
devnet balance has no price to look up. It did that straight from the browser
against `api.mainnet-beta.solana.com`, which answers a handful of requests and
then returns a bare `403` — so the scanner failed for every visitor, including
on the deployed site.

The obvious fix is the wrong one. `NEXT_PUBLIC_SCAN_RPC_URL` is **compiled into
the client bundle**: setting it to a keyed endpoint publishes that key to
everyone who loads the page. The project already refuses that trade for
`NEXT_PUBLIC_RPC_URL`, and §6 verified no chunk carries a key. So the endpoint
moved to the server instead, as `POST /rpc` on the publisher, configured by
`SCAN_RPC_URL` in the publisher's own environment.

That adds an unauthenticated, any-origin, public endpoint that spends the
operator's RPC quota. Three things bound it:

**An allowlist, not a denylist.** `getBalance`, `getTokenAccountsByOwner`,
`getMultipleAccounts` — what the scanner calls and nothing else. A denylist
would eventually forward `sendTransaction` or a subscription method to
somebody's paid endpoint. Reconstructing the upstream request from three parsed
fields, rather than forwarding the caller's body, means an unknown field cannot
ride along either.

**Its own budget.** 120 upstream calls a minute, separate from the CoinGecko
budget, and a hard refusal rather than a queue. Shared, a burst of scans could
starve the publishing loop's own price lookups; queued, the loop would wait
behind strangers. Over budget is a 429.

**The upstream URL never appears in a response.** `reqwest` puts the full URL in
its error `Display`, so returning a transport error unmodified would publish the
API key in a 502 body — to anyone who can make the upstream fail, which is
anyone at all. `redact` strips it, `host()` reports the hostname alone, and
`r3_a_proxy_error_never_echoes_the_upstream_url_that_carries_the_key` asserts a
planted secret is absent from the served body.

**What this does not fix.** The proxy still spends one operator's quota for all
callers, so a determined stranger can exhaust it and make the scanner fail for
everyone — a denial of service against a read-only page, bounded per minute and
costing the operator nothing but rate limit. There is no per-caller limit and no
authentication, which is the right trade for a public demo and the wrong one for
anything with a bill attached.
