# Measurements

All figures produced by executed code on 2026-12-09. Reproduce with the commands
shown. Update this file whenever the program changes.

## Environment

| Component | Version |
|---|---|
| Anchor | 1.2.2 (`avm use 1.2.2`) |
| platform-tools | v2.3.3 (Anchor-managed) |
| Target | `sbpfv3-solana-solana` |
| Host rustc | 1.89.0 (pinned by `rust-toolchain.toml`) |
| Agave CLI | 3.0.13 |
| `solana-winternitz` | 0.3.0 |
| LiteSVM | 0.15.0 (in-crate dev-dependency) |

## Winternitz primitive sizes

| Quantity | Bytes |
|---|---|
| Signature | 849 |
| Verifying key | 41 |
| Digest consumed | 32 |

Derived from the crate's constants: `SALT_LEN = 21`, `ELEMENT_LEN = 23`,
36 chains, `PARAMETER_LEN = 18`.

## Compute units

Measured with a minimal framework-free program so the figure is the verification
itself, not Anchor overhead. Two instruction tags were compared and subtracted.

### Isolated (framework-free spike)

| Measurement | CU |
|---|---|
| Parse instruction data only (baseline) | 65 |
| Parse + one verification | 34,384 |
| **Verification alone (delta)** | **34,319** |
| Including a `SetComputeUnitLimit` instruction | 34,534 |

### Real Anchor program (`update_price`, test F8)

| Measurement | CU |
|---|---|
| Reject before verifying (e.g. `FuturePrice`) | 3,504 |
| **Full `update_price`, signature verified** | **37,816** |

These decompose consistently: 34,319 (verification) + ~3,497 (Anchor framing,
account checks, Keccak digest of the 181-byte canonical message) = 37,816. The
isolated spike and the shipping program agree, so the Anchor overhead is about
3.5k CU and the verification dominates.

Context: one instruction's default budget is 200,000 CU and a transaction's
ceiling is 1,400,000 CU. The crate's README quotes ~34,800 on SBPF v3.

`plan.md` §6.4 estimated 0.4–0.9M CU. The estimate was high by roughly 20×
because it assumed SHA-256 chains over every message byte rather than the
DKKW25 target-sum construction.

### Live on devnet (first real signed updates, 2026-12-09)

Five feeds created and each updated once from real CoinGecko data. Program
`D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD`.

| | |
|---|---|
| `update_price` CU (program) | **37,818** |
| `update_price` CU (incl. ComputeBudget ix) | 37,968 of the 60,000 requested |
| Transaction size | **1,185 bytes**, as predicted by test F8 |
| End-to-end latency | 2.8–3.6 s (CoinGecko fetch + sign + submit + `confirmed`) |
| `init_feed` transaction | 349 bytes |
| Cost, 5 feeds created | 0.0038 SOL |
| Fee per update | 0.000005 SOL |

The 37,818 CU against 34,319 measured in isolation is the ~3,500 CU of Anchor
account deserialisation and the `PriceUpdated` event on a real feed. The 60,000
limit in `chain.rs` therefore has about 37% headroom.

Verified on-chain after the first pass: `seq` advanced 0 → 1 on all five, and
each feed's `current_key` equals the `next_key` that was inside the signed
payload — the rotation is driven by the signature, not by the submitter.

### Live attestations verified by the browser's library

The five attestations the publisher wrote were checked with
`@noble/post-quantum`, the library the frontend will use — not the Rust signer:

| | |
|---|---|
| ML-DSA signature verifies | 5/5 |
| `keccak256(ml-dsa pubkey)` equals the on-chain `publisher_id` | 5/5 |
| Payload carries the `PERMAFROST:PRICE:v1` domain tag | 5/5 |
| Payload length | 181 bytes |
| Tampered payload rejected | 5/5 |

This closes the loop that gate G2 opened with synthetic vectors: a real price,
signed by the real publisher key, verified by the real browser library, bound to
real on-chain state.

### Vault instructions (test V10, LiteSVM)

| Instruction | Data | Transaction | Slack | CU |
|---|---|---|---|---|
| `withdraw_pq` | 914 B | 1,150 / 1,232 | 82 B | 38,404 |
| `lockdown` | 906 B | 1,109 / 1,232 | 123 B | 37,454 |

`withdraw_pq` is the tightest *instruction* in the program by account count,
but not by size: it carries no price, exponent, liquidity or timestamps, so it
is 35 bytes smaller than `update_price` despite the extra account. This
**corrects the 9-byte estimate** in `docs/decisions.md` D5, which predated the
instruction. The buffer-PDA fallback planned for it is not needed.

### Vault exercised on devnet (2026-12-09)

A full lifecycle through `oracle-publisher vault`, against the live program.
Vault `6zRvu7VQMGbXvVyyz2XoAAAara9G1npSDXBvkmdXcNqk`, $100/day cap,
SOL/USD feed.

| Step | Transaction | Result |
|---|---|---|
| `open_vault` | 358 B | Hybrid, seq 0 |
| `deposit` 0.5 SOL | 252 B | balance 0.5007 SOL |
| `withdraw_pq` 0.1 SOL | 1,190 B | seq 0 → 1, key rotated, salt trial 29 |
| `withdraw_ed25519` 0.1 SOL | 253 B | charged $6.287 of $100 |
| `withdraw_ed25519` 10 SOL | — | refused, `DailyLimitExceeded` ($628.70 vs $93.71 left) |
| `lockdown` | 1,149 B | mode → PqOnly, seq 1 → 2 |
| `withdraw_ed25519` after | — | refused, `VaultLocked` |
| `withdraw_pq` after | 1,190 B | **still works**, seq 2 → 3, salt trial 71 |

`withdraw_pq` measures 1,190 bytes here against V10's 1,150 in LiteSVM: the
difference is the ComputeBudget instruction a real submission adds, which
confirms the ~41-byte allowance in `docs/decisions.md` D5's correction.

The last two rows are the point of the design: lockdown kills the
quantum-vulnerable path and leaves the hash-based one working.

Salt trials were 29 and 71 of the 4,096 allowed — tens of attempts is normal
for the DKKW25 target-sum construction.

Every transaction above is on devnet and can be read back. Signatures, in order:

| Step | Signature |
|---|---|
| `open_vault` | [`4PbGffRf…`](https://explorer.solana.com/tx/4PbGffRfxu7hTY5D3Tu4LX1d52qe3bcp3CLXooD8ANMX41q8cMhGCQMdSJcA4fk2augHEuo3smP7yeg5jNcQQYC5?cluster=devnet) |
| `deposit` | [`3ggcoKP3…`](https://explorer.solana.com/tx/3ggcoKP3UV8KcsVFSfz55TDK6VVAQ8GpVmrX42hjqupJayBwAgfNbZCuM5zhurYqzYp2oG61VnyqDA5kUqwkgq2A?cluster=devnet) |
| `withdraw_pq` | [`5btcqrpb…`](https://explorer.solana.com/tx/5btcqrpbPrzX9rM5vFvVtMDqAzurCPmg3F9oAxPH5F3mVTyHevSr2CcT673rzdNpd6pmP5GFtUdJPTph8zccJtdx?cluster=devnet) |
| `withdraw_ed25519` | [`56Wqvsok…`](https://explorer.solana.com/tx/56WqvsokZhKyVqVEkypcJ9dJ76opSXRBN1L1GBgdFC9GVdNMgQXm8spCRgEyKuD34YVA9nEmQ3r1MjkegQ5e45JU?cluster=devnet) |
| `lockdown` | [`4LJXLRuC…`](https://explorer.solana.com/tx/4LJXLRuCYkKBYjqJh9gRXXU23sykV3Gdgwbk4kV7BiQo9Phtc47HZbyPTg4qttAUwdC8kKrstVpjTsAoQkqiGBBw?cluster=devnet) |
| `withdraw_pq` after lockdown | [`42i4BcfC…`](https://explorer.solana.com/tx/42i4BcfCvwE1Zt9KetdApEknvFKzsuVbQFaLqYNFfxqDFKnqhtC2gHhGUWSkHdpwhL11VpxHsTiwMT8vALcTPhn2?cluster=devnet) |

Five vaults exist on devnet in total (`getProgramAccounts` on the program, filtered
by the `Vault` discriminator `d308e82b02987577`). Their live state independently
confirms a property otherwise only asserted by the source: **the daily cap applies
to the hot key alone.** Vault `A3VNMaqsBKwonXeT5sKKmGa3rp7wok6mQbAcA2mkAbYc` has one
`withdraw_pq` and no hot withdrawal, and reads `spent_usd_e6 = 0`; vault
`7pVFh383BxHhoXWfzRBLgNdVGfinUiNbCEo8EJzY3ZE7` has one hot withdrawal and no PQ
withdrawal, and reads `$0.60`.

**Scope of this evidence.** All eighteen vault transactions on devnet carry exactly
one signature, with the publisher's relayer as fee payer — so the relayer was also
acting as the vault's Ed25519 hot key. That is the `oracle-publisher vault` path.
The browser builds the same instruction bytes (gate G3 proves byte-equality) and
submits through `sendAndConfirm` in `app/src/lib/program.ts`, but `withdraw_ed25519`
declares `owner: Signer`, so a wallet-signed submission would appear on chain as a
second signature, or as a single signature with the wallet as fee payer. Neither has
been observed in that set. The section below closes that gap.

### The browser path, proven on devnet (2026-12-11)

Until this run, nothing built in a browser had ever landed: `verify-vault.mts`
stops at `simulateTransaction`, which commits nothing. A headless Chromium was
pointed at the real dev server and driven through the real UI. The only
substitution is the wallet extension, replaced by a stub `window.solana`
implementing the `Injected` contract in `app/src/lib/wallet.ts` — the three
members the app actually uses. The private key stays in node; the page asks for
a signature over `tx.serializeMessage()` through an exposed binding and never
sees it.

Vault `7nhHhNSs842bgFXairbRUeJnKx6u8uBirsms5KuyopMn`, owner
`9TKQH9U9RrCdrD9a1HbHS6Yft76rjr4isjF12g96bXXo`:

| Step | Wire | CU | Signature |
|---|---|---|---|
| `open_vault` | 358 B | 11,418 | [`2hZK4mGN…`](https://explorer.solana.com/tx/2hZK4mGNaD9M35zuzb6fKN3AP7Wq7TZFZqbTr8pbWNEfkD1fPhKi4sZse9E6XnEwW2Qa97o9EZpbZnB5EfaKJEu6?cluster=devnet) |
| `deposit` 0.2 SOL | 252 B | 4,456 | [`4ZLc3mU6…`](https://explorer.solana.com/tx/4ZLc3mU6berwi5YEAoM3BcJyW8ur59AR6k5ezso3o4MEXBSQKXCnyNbByizz6Q98XVskqxh9vFXJtkEfAuriC9GQ?cluster=devnet) |
| `withdraw_ed25519` 0.05 SOL | 253 B | 4,744 | [`ePiqc8tK…`](https://explorer.solana.com/tx/ePiqc8tKYc4UCti3C8cTibpsCawiEGmCkzGGGCUoswUa98KVtXHnNG47PSVnYCbbf7XyeRBEyqKs625J4AvpGiX?cluster=devnet) |
| `withdraw_pq` 0.02 SOL | 1,158 B | **38,404** | [`2BQMV8on…`](https://explorer.solana.com/tx/2BQMV8on47TnqQ3SrUwwMtGdEPYerUxBDKFRGtWwgNtwqDH7rbvtWhfmwsWhAUe35hESxCGe34kKuQnnmnpA88bB?cluster=devnet) |

All four have the **browser wallet as fee payer and sole signer**, which is the
shape the CLI cannot produce: `withdraw_ed25519` declares `owner: Signer`, so
this is the wallet's own signature, not the relayer's. Final vault state reads
`seq 1`, `mode Hybrid`, `spent $2.87` — the hot withdrawal was charged against
the cap and the Winternitz key at position 0 was retired exactly once.

`withdraw_pq` measures 1,158 bytes from the browser against 1,190 from the CLI
and 1,150 in LiteSVM; the spread is the ComputeBudget instruction and blockhash
encoding, all three inside the 1,232-byte limit. Its 38,404 CU is the same
figure the WASM signer's own gate reports, so the browser's Winternitz signature
costs the chain exactly what the native one does.

**What this does not cover.** A real extension's approval dialog and its
`connect` UX are untested; the stub always agrees. Everything between the click
and the confirmed signature — message construction in `pq-core` via WASM,
`prepareOpenVault`/`prepareWithdrawEd25519`, serialisation, `sendAndConfirm`,
and confirmation polling — is the shipped code.

Re-run verbatim from the committed script, the whole sequence reproduced on a
second vault — `4s1jm5CT…`, `4GrK8N75…`, `kWG3RZnM…`, `2qJKShnB…`, same four
instructions, same payer, all confirmed. The figures above are from the first
run.

The harness is `app/scripts/verify-browser.mjs`. It is deliberately not wired
into `package.json`: it needs `playwright-core`, `tweetnacl` and `bs58`, which
are not in the app's dependency graph, and a Chromium with its system
libraries. The script's header says how to run it.

## Transaction wire sizes

Real signed transactions, serialised and measured. Limit is **1,232 bytes**.
Each row includes a `SetComputeUnitLimit` instruction and one Ed25519 fee-payer
signature. Each extra account key costs **33 bytes**.

| Instruction | Data | Accounts | Tx size | Headroom | |
|---|---|---|---|---|---|
| `update_price` **(measured, test F8)** | **942 B** | 1 (feed) | **1,145 B** | **87 B** | fits |
| `update_price` + ComputeBudget ix | 942 B | 1 (feed) | 1,185 B | 47 B | fits |
| `update_price` | 942 B | 2 | 1,218 B | 14 B | fits |
| `update_price` | 942 B | 3 | 1,251 B | −19 B | **over** |
| `withdraw_pq` | 947 B | 2 (vault + destination) | 1,223 B | 9 B | fits |
| `withdraw_pq` | 947 B | 3 | 1,256 B | −24 B | **over** |
| `lockdown` | 907 B | 1 (vault) | 1,150 B | 82 B | fits |
| `update_price` via `solana-xmss` | 1,089 B | 1 | 1,332 B | −100 B | **over** |

Instruction data breakdown for `update_price` (942 B):
8 discriminator + 8 seq + 8 price + 4 expo + 8 liquidity + 8 source_ts
+ 8 publish_ts + 41 next_key + 849 signature.

### Reproduce

```sh
# Program build + F1-F4 and F8 tests, including the size assertion
anchor build && cargo test -p permafrost --test test_feed -- --nocapture
```

## Pending measurements

- [x] `update_price` CU under Anchor — **37,816 CU**, F8 passing
- [x] `withdraw_pq` and `lockdown` CU — **38,404** and **37,454**, V10
- [x] End-to-end publish latency (CoinGecko fetch → confirmed) — **2.8–3.6 s**
- [x] WASM signing time — below, on the node target rather than in a browser
- [x] WASM signing time measured inside a real browser — **1.7–3.2 ms**, below

## WASM signing cost (node target, 2026-12-10)

Measured on `app/.wasm-node`, built from the same crate as the browser bundle;
`./pq-wasm/run.sh` holds every deterministic export byte-identical across
wasm32 and native, so the work being timed is the same work. A browser adds its
own JIT and startup, so these were treated as a floor rather than a substitute
for a browser number. The browser has since been measured, in the section after
this one, and lands close enough that run-to-run noise covers the difference.

| Operation | Time |
|---|---|
| `keccak256` | 0.01 ms |
| `vault_domain` | 0.01 ms |
| `recovery_phrase_to_seed` (24 words) | 0.06 ms |
| `wots_verify` | 0.20 ms |
| `vault_key_at` | 0.50 ms |
| `sign_lockdown_json` | 1.50 ms |
| `sign_withdraw_sol_json` | 1.87 ms mean |

Signing is the only one with a tail worth reporting, because its cost is a
**variable salt search** — the DKKW25 target-sum construction retries until the
digest's checksum lands in range. Over 300 signatures:

| | Time | Salt trials |
|---|---|---|
| mean | 1.87 ms | 129 |
| median | 1.68 ms | 90 |
| p95 | 3.34 ms | 377 |
| max | 8.47 ms | 955 |

None of the 300 exceeded the 4,096-trial cap; the worst leaves **4.3× headroom**.
The devnet lifecycle's trials of 29, 71 and 273 sit inside this distribution, so
they were ordinary draws rather than luck.

Signing a withdrawal in the browser therefore costs single-digit milliseconds,
and the cap is not a practical risk. The same run re-confirms the primitive
sizes independently of the Rust tests: signature **849 B**, verifying key
**41 B**, canonical vault message **186 B**, and
`digest == keccak256(message)`.

## WASM signing cost (real browser, 2026-12-11)

The same `sign_withdraw_sol_json` the vault page calls, timed in Chromium
through the same `/pq/` bundle the page loads, by
`app/scripts/measure-wasm-browser.mjs`. 300 signatures per run, each at a
distinct key position, none broadcast. One signature from each run is checked
with `wots_verify`, so the timed calls are known to be real signatures.

The first run measured 3.22 ms and the second 2.16 ms, so one run is not a
figure. Five:

| Run | mean | p50 | p95 | salt trials, mean |
|---|---|---|---|---|
| 1 | 3.22 ms | 2.70 ms | 7.30 ms | 105.7 |
| 2 | 2.16 ms | 2.10 ms | 3.70 ms | 105.9 |
| 3 | 2.99 ms | 2.80 ms | 4.80 ms | — |
| 4 | 2.64 ms | 2.50 ms | 4.40 ms | — |
| 5 | 1.72 ms | 1.60 ms | 3.00 ms | — |

**1.7–3.2 ms, median run 2.64 ms mean and 2.50 ms p50.** The node target's
1.87 ms sits inside that range, so on this machine the browser and node cost
about the same for the same work: the 1.9× spread between runs is larger than
any browser-versus-node difference, and the machine was running the publisher
loop and a dev server throughout. Anyone quoting a single run of this —
including an earlier version of this section — is quoting noise.

What is stable across runs is the salt-trial distribution: mean ~106, p95 329,
worst observed 717 against the 4,096 cap. That is the number that matters for
the DKKW25 target-sum search, and it leaves 5.7× headroom.

Measured on HeadlessChrome 153 under WSL2. Signing is not the user-visible cost
in any case: the transaction it produces takes seconds to confirm, so a few
milliseconds of signing is invisible next to it.

## Test status

**154 Rust tests, 0 failed**, 2026-12-12 — but they need *two* commands, and
this table used to list only the first:

```sh
cargo test --workspace                              # 63
(cd services/oracle-publisher && cargo test)        # 91
```

The publisher is its own workspace root, deliberately: its `reqwest`, `tokio`
and `ml-dsa` dependencies must not re-resolve the program's `Cargo.lock`, which
pins three solana crates to wincode 0.5.x. The consequence nobody wrote down is
that `cargo test --workspace` at the repo root does not reach it, so for a while
this doc claimed 61 tests for a project that had 143.

| Target | Count |
|---|---|
| `permafrost` unit (`src/lib.rs`) | 2 |
| `permafrost` `tests/test_feed.rs` | 6 |
| `permafrost` `tests/test_vault.rs` | 18 |
| `pq-core` unit (`src/lib.rs`) | 19 |
| `pq-core` `tests/usd_math.rs` | 8 |
| `pq-core` `tests/kdf_signing.rs` | 5 |
| `pq-core` `tests/interop_vectors.rs` | 4 |
| `pq-core` doctest | 1 |
| **root workspace** | **63** |
| `oracle-publisher` unit (`src/lib.rs`) | 91 |
| **publisher workspace** | **91** |

The two gate crates under `gates/*/rust` are separate again and run from
`./gates/g2-mldsa/run.sh` and `./gates/g3-wasm/run.sh`.

### Feed (`tests/test_feed.rs`)

| Test | Proves |
|---|---|
| F1 | Two consecutive updates apply and the key rotates each time |
| F2 | A price the publisher never signed is refused (`InvalidSignature`) |
| F3 | A landed update cannot be replayed (`InvalidSeq`) |
| F4 | A spent key cannot authorise the next position (`InvalidSignature`) |
| F8 | Transaction fits the 1,232-byte packet; CU recorded |

### Vault (`tests/test_vault.rs`)

| Test | Proves |
|---|---|
| V1 | Open, deposit and `withdraw_pq` rotate the key; a spent position cannot be replayed |
| V2 | A signature is bound to its amount, its destination and its position — three separate refusals |
| V3 | The USD cap holds within a day and the window resets on the next |
| V4 | A stale feed cannot authorise a withdrawal, and a substituted feed account is refused |
| V5 | A non-owner signer is refused on the Ed25519 path |
| V6 | Lockdown disables Ed25519 but not the PQ path, and a withdrawal signature cannot be replayed as a lockdown |
| V7 | A withdrawal below the rent floor is refused; zero amounts are refused on both paths |
| V8 | One lamport still costs the daily allowance something |
| V9 | A different policy derives a different address |
| V10 | CU and transaction sizes, asserted against 1,232 bytes |

### `pq-core`

| Test group | Proves |
|---|---|
| `u2_*` | Decimal price parsing, incl. real 45-digit CoinGecko strings |
| `m1`-`m8` | USD-per-lamport arithmetic: rounding is always up, no overflow at the extremes, monotonic in the amount |
| `k1`-`k6` | Key material is deterministic, and domain-separated by feed and position |
| `s1`-`s5` | Derived material signs and verifies; signing is byte-identical on retry; positions are isolated |
| `i1`-`i3` | Frozen cross-language vectors: `publisher_id`, its sensitivity to every key byte, and the full canonical `PriceUpdate` encoding |

### Frontend and devnet suites

Outside `cargo test`, because they need a live RPC and a live API. **177 checks**,
all green on 2026-12-11:

| Suite | Checks | Proves |
|---|---|---|
| `npm run verify:live` | 57 | The oracle page's reads and in-browser verification against devnet, plus the three chain-comparison outcomes and the publisher-identity binding forced rather than waited for |
| `npm run verify:scan` | 48 | Integer money arithmetic, and the 72-byte token-account slice against `jsonParsed` |
| `npm run verify:vault` | 72 | Wallet shapes, wire-format byte equality, and every vault instruction by `simulateTransaction` — including each refusal by its specific error code |

`verify:vault` needs a fee payer to simulate against:

```sh
VERIFY_FEE_PAYER=$(solana-keygen pubkey keys/relayer.json) npm run verify:vault
```

Without it the devnet half is skipped and the suite reports **48 of 72** with a
note saying so. It simulates and never sends, which is what makes it
repeatable: a one-time key survives a simulation, so the negative cases can run
again.

`withdraw_pq` costs **38,552 CU** under devnet simulation against V10's
**38,404** in LiteSVM. A real submission from the browser settled what the gap
is: the program consumed **38,404** — the LiteSVM figure exactly — and the
transaction **38,554**, the extra 150 being the ComputeBudget instruction. So
simulation was reporting the transaction total, within 2 CU.

This doc previously said the frontend quoted the devnet figure "since that is
what a user's transaction will cost". That was a guess, and it was 32 bytes and
one indirection wrong: the page advertised 1,190 bytes while the transaction it
sends measures 1,158. Both figures on the button now come from a submission the
page itself made.

## Gate G2 — ML-DSA-65 interop (`./gates/g2-mldsa/run.sh`)

RustCrypto `ml-dsa` 0.1.2 against `@noble/post-quantum` 0.8.0, signing a real
181-byte `PriceUpdate::canonical_bytes()`. **13 checks, all passing.**

| Quantity | Value |
|---|---|
| Verifying key | 1,952 bytes |
| Signature | 3,309 bytes |
| Seed | 32 bytes |
| Expanded secret key | 4,032 bytes |
| Cross-verification | both directions |
| Deterministic signatures | byte-identical across languages |

noble signs **hedged by default**; `{ extraEntropy: false }` is required to
reproduce Rust's bytes. Both modes verify in both languages — see
`docs/decisions.md` D13.

## Gate G3 — Winternitz signing in WASM (`./gates/g3-wasm/run.sh`)

The signer compiled to `wasm32-unknown-unknown`, signing a `VaultAction` in
node. **16 checks, all passing.** WASM and native agree byte for byte on the
verifying key, next key, digest, signature, message and salt trial index.

| Quantity | Value |
|---|---|
| `g3_bg.wasm` | 39 KB (release, `wasm-opt`) |
| Signing time | ~9–11 ms |
| Salt trials for this vector | 57 of 4,096 allowed |
| Verifying key / signature / message | 41 B / 849 B / 186 B |

See `docs/decisions.md` D14, including the getrandom-on-wasm32 trap.

### A note on negative tests

F2/F3/F4 assert the *specific* Anchor error, not merely that the transaction
failed. An earlier revision asserted only `is_err()` and f2 "passed" while
actually failing on `FuturePrice` — it would have kept passing with signature
verification entirely broken. Negative tests in this repo must name the error
they expect.

## HTTP API response sizes

Measured against the live publisher state on 2026-12-09 (five feeds, eight
attestations each) with `curl ... | wc -c`.

| Endpoint | Bytes |
|---|---|
| `GET /health` | 715 |
| `GET /feeds` | 5,437 |
| `GET /feeds/sol-usd/history?limit=50` | 1,758 |
| `GET /feeds/sol-usd/latest` | 13,027 |
| `GET /feeds/sol-usd/history?limit=50&full=true` | 71,646 |

`/feeds` is 5.4 KB because it carries the 1,952-byte ML-DSA verifying key as
hex, once. Repeating it per feed would have made it 20 KB for the same
information.

The last two rows are the same eight records. Signatures are 97% of the bytes,
which is why `/history` omits them unless asked: a chart needs 1.8 KB, and the
verification panel needs one `/latest`. Had history defaulted to `full`, a
50-point chart would have cost 72 KB — and 430 KB once the history is long
enough to fill the limit.

`/latest` is 13 KB and irreducible: 8.5 KB of signatures plus the 3.9 KB
verifying key is what a browser needs to verify an update without trusting the
server.
