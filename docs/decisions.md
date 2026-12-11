# Decision record

Measured decisions from Day 1 (2026-12-09). Each one replaces an assumption in
`plan.md`. Numbers come from executed code, not estimates — see
`docs/measurements.md` for how they were produced.

---

## D1 — Winternitz crate: `solana-winternitz` 0.3.0, not `winterwallet-core`

`plan.md` §5.1 preferred `winterwallet-core` and listed `solana-winternitz` as a
fallback "by Dean Little". Both attributions were wrong, and the ranking was
backwards.

| | `winterwallet-core` 0.1.0 | **`solana-winternitz` 0.3.0** |
|---|---|---|
| Downloads | 197 | ~6,000 |
| Repository | none published | `blueshift-gg/solana-winternitz` |
| Author | — | L0STE |
| Licence | MIT | MIT |
| Scheme | SHA-256 chains | **DKKW25 target-sum, Keccak-256** |

`solana-winternitz` is maintained, has a published repo and CI, and implements a
2025 construction ([DKKW25](https://eprint.iacr.org/2025/055)) that is
materially cheaper on-chain. It is explicitly built around the `sol_keccak256`
syscall. Its README states it is unaudited; so is the alternative.

**Chosen: `solana-winternitz` 0.3.0.** Do not use 0.1.x — the crate's own README
says those releases are a different, checksum-less scheme that "must not be used".

## D2 — Winternitz parameters are fixed, so `plan.md`'s `N` tuning does not exist

`plan.md` §5.1 planned to tune a parameter `N` (16–32) to trade signature size
against security, starting at `N = 24`. The crate exposes no such parameter:

| Constant | Value |
|---|---|
| Signature | **849 bytes** (21-byte salt + 36 chains × 23 bytes) |
| Verifying key | **41 bytes** (23-byte leaf + 18-byte parameter) |
| Digest consumed | 32 bytes, caller-supplied |

The §6.4 fallback "lower N to 22 or 20" is therefore **not available**. If a
transaction does not fit, the levers are account count and payload fields, not `N`.

## D3 — The verifying key is 41 bytes, so there is no 32-byte "root"

`plan.md` §5.3 and §6.1 model the public key as a 832-byte key merkleised to a
32-byte `root`, with `next_root: [u8;32]` in every signed message. The crate's
public key *is* 41 bytes; there is no merkleisation step and no root.

Every occurrence of `next_root`/`current_root` becomes `next_key`/`current_key`
at **41 bytes**, costing 9 extra bytes per signed message. Accounted for in D5.

## D4 — Compute units are a non-issue; transaction size is the binding constraint

`plan.md` §6.4 estimated 0.4–0.9M CU and feared the 1.4M ceiling, listing
Pinocchio and instruction-splitting as fallbacks.

Measured: **34,319 CU** for one verification — about 2.5% of a single
instruction's default 200,000 CU budget. The §13 risk "Compute > 1.4M CU" is
closed, and the Pinocchio fallback is unnecessary for CU reasons.

The real constraint is Solana's **1,232-byte transaction packet limit**.

## D5 — Every PQ-signed instruction has a hard account budget

Measured wire sizes of real signed transactions (see `docs/measurements.md`):

| Instruction | Data | Accounts | Tx size | Headroom |
|---|---|---|---|---|
| `update_price` | 942 B | 1 | 1,185 B | 47 B |
| `update_price` | 942 B | 2 | 1,218 B | 14 B |
| `update_price` | 942 B | 3 | — | **over** |
| `withdraw_pq` | 947 B | 2 | 1,223 B | **9 B** |
| `withdraw_pq` | 947 B | 3 | — | **over** |
| `lockdown` | 907 B | 1 | 1,150 B | 82 B |

Each additional account key costs 33 bytes. Consequences:

- `update_price` takes **only the feed account**. The clock is read with
  `Clock::get()` (a syscall) so no sysvar account is needed.
- `withdraw_pq` takes **exactly vault + destination**. It cannot also take
  `system_program`, which is only survivable because the program owns the vault
  PDA and debits its lamports directly rather than via CPI. `plan.md` §6.2 noted
  this as an aside; it is now load-bearing.
- If headroom is ever needed, the fix is **v0 transactions with an address
  lookup table** (≈1 byte per account key instead of 33), not a smaller `N`.

### Correction, 2026-12-09: `withdraw_pq` has 82 bytes of slack, not 9

The 9-byte figure above was an estimate made before the instruction existed.
Test V10 measures the built transaction:

| | Data | Transaction | Slack | CU |
|---|---|---|---|---|
| `update_price` | 942 B | 1,185 / 1,232 | 47 B | 37,818 |
| `withdraw_pq` | 914 B | **1,150 / 1,232** | **82 B** | 38,404 |
| `lockdown` | 906 B | 1,109 / 1,232 | 123 B | 37,454 |

`withdraw_pq` is roomier than `update_price` despite carrying an extra account,
because its arguments are smaller: no price, expo, liquidity or timestamps.
Subtracting a ComputeBudget instruction (~41 B including its program key)
leaves about 41 bytes — still one spare account key.

So the planned fallback for this instruction, a `write_sig` buffer PDA followed
by a second instruction, is not needed. The account list stays at vault +
destination, and the budget rule in `CLAUDE.md` still holds: one more account
is possible, two is not.

## D6 — `solana-xmss` cannot be used on-chain here

The 256-signatures-per-key alternative (`solana-xmss`, 1,037-byte signature) is
attractive because it removes per-update key rotation. Measured: `update_price`
via XMSS is **1,332 bytes — 100 bytes over the limit.**

So `plan.md` §15's roadmap item "XMSS/Merkle-tree keys" is a real, published
crate, but it needs lookup tables or a buffer-PDA split first. WOTS with
per-update rotation is now a *measured* choice.

## D7 — Toolchain: Anchor 1.2.2, not 0.31.1

`plan.md` §4.1 assumed Anchor via `avm` at the then-installed 0.31.1. That
combination **cannot build this project**:

- `anchor build` on 0.31.1 pins platform-tools **v1.51 (rustc 1.84.1 / cargo 1.84.0)**.
- `solana-winternitz` is **edition 2024** with `rust-version = 1.89`.
- Result: `feature 'edition2024' is required ... not stabilized in this version of Cargo`.
- There is no older crate release to retreat to: 0.2.0 is also edition 2024, and
  0.1.x is unsafe.

**Anchor 1.2.2** manages platform-tools **v2.3.3**, targets **SBPF v3**, builds
`solana-winternitz` cleanly, generates the IDL, and ships **LiteSVM as an
in-crate dev-dependency** with `cargo test` as the default test runner — which
is exactly the Rust-test approach `plan.md` §9 wanted.

The host toolchain is pinned by `rust-toolchain.toml` to **1.89.0** (Anchor's
choice, for LiteSVM compatibility). Building the LiteSVM harness standalone
against litesvm 0.18.3 instead requires host rustc ≥ 1.97.

## D8 — Keccak-256 everywhere, via `solana-keccak-hasher`

`plan.md` §6.1 used `sha256` for PDA seeds and publisher ids. Since the
signature scheme is Keccak-based, the project uses **Keccak-256 throughout** so
there is one hash family to reason about.

`solana-keccak-hasher` 3.1.0 resolves to the `sol_keccak256` syscall on-chain
and to `sha3` off-chain from the same call site, so the program, the publisher
and the browser produce identical digests by construction. The off-chain `sha3`
dependency is target-gated and never enters the on-chain build.

## D9 — Signing is seed-derived through `hazmat`, not the file-backed signer

The crate's recommended `SigningKey` is backed by a `once.key` file with a lock
and its own replay record. That does not fit two of our three signers (a browser
wallet, and a publisher whose key position must be dictated by on-chain `seq`).

`hazmat::SecretKey::generate(fill)` and `from_secrets(secrets, parameter)` take
caller-supplied bytes, which lets us keep `plan.md` §5.2 exactly as designed:
**the on-chain `seq` is the key position**, and the key for a position is derived
from a seed plus that position, so no local counter can drift.

`hazmat` enforces no usage state — that is explicitly the caller's job. So
§5.2's write-ahead/rebroadcast discipline is mandatory, not optional, and the
crate's own warning applies: *never* re-sign a different message at a spent
position.

## D10 — Three dependency pins are load-bearing

The `anchor-lang` 1.2.2 + LiteSVM 0.15 graph is built on **wincode 0.5.x**.
Three crates moved to wincode 0.6.x in later releases:

| Crate | Pin | First bad version | Why it drifts |
|---|---|---|---|
| `solana-address` | **2.6.1** | 2.7.0 | bumped to `wincode ^0.6` |
| `solana-instruction` | **3.4.0** | 3.5.1 | pulls `solana-instruction-v4` → `solana-pubkey ^4.3` |
| `solana-pubkey` | **4.2.0** | 4.3.0 | requires `solana-address ^2.8` |

When any one drifts, `solana-system-interface` receives an `Address` whose
wincode trait impls come from the other version. The on-chain `.so` still builds
— only the **IDL build** fails, with ~28 repetitions of
`the trait bound 'Address: SchemaRead<'de, __WincodeConfig>' is not satisfied`.
The error names neither the duplicate crate nor the cause, and it arrives after
a full compile.

They drift from something as ordinary as adding `solana-hash = "4"` as a
dev-dependency, or a bare `cargo update`.

Guard: `./scripts/check-pins.sh`, which also asserts that
`solana-bls-signatures` is the only crate left on wincode 0.6.x (it is isolated
and does not exchange `Address` with `solana-system-interface`).

## D11 — Build the repo on the Linux filesystem, not /mnt/*

A full build from `/mnt/d` measured **23m23s wall-clock for 3m28s of CPU** —
about 85% of the time waiting on WSL's `drvfs` translation layer. Over a
four-day build with two people and frequent full rebuilds (every dependency
change invalidates the graph), this is the single largest avoidable cost in the
project.

`./scripts/move-to-linux-fs.sh` copies the repo to `~/permafrost`, excluding
build artifacts, and leaves the original untouched.

## D12 — The program ID is `D1vxy…`, and its keypair is not in the repo

Day 1 left two program IDs in play. `declare_id!`, `Anchor.toml` and
`.env.example` all named `2aGt83rSnzb1BwuGYBBMFg45pm3r9j4CBTQre2kbpQ3L`,
recovered from `Anchor.toml` after a shell redirect truncated `lib.rs`. But the
only keypair on disk, `target/deploy/permafrost-keypair.json`, is
`D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD` — Anchor regenerates that file
whenever it is missing, and the original private key for `2aGt83…` was gone.

Nothing had been deployed, so the fix was to adopt the ID we hold the key for.
All four references now say `D1vxy…`.

Two operational consequences:

1. **A mismatch between `declare_id!` and the deployed address is not a build
   error.** The program compiles, deploys, and then fails every instruction at
   runtime with `DeclaredProgramIdMismatch`. Always confirm
   `solana-keygen pubkey target/deploy/permafrost-keypair.json` equals
   `declare_id!` before deploying.
2. **`target/` is gitignored, so the program keypair is not version-controlled
   — and `cargo clean` deletes it.** Losing it means the deployed program can
   never be upgraded; only redeployed at a new address, orphaning every feed and
   vault PDA. A copy now lives at `keys/program-permafrost.json`, which `cargo
   clean` does not touch. `keys/` is also gitignored, so **that file must be
   backed up off this machine.**

## D13 — G2 passed: Rust and noble agree on ML-DSA-65, but not on signing mode

Gate G2 compared RustCrypto `ml-dsa` 0.1.2 against `@noble/post-quantum` 0.8.0
over a real 181-byte `PriceUpdate::canonical_bytes()`. Thirteen checks, both
directions, all passing — reproducible with `./gates/g2-mldsa/run.sh`:

- The same 32-byte seed produces the same 1952-byte verifying key.
- Each library verifies the other's signatures.
- In deterministic mode the 3309-byte signatures are **byte-identical**.
- `keccak256(pubkey)` agrees, so `publisher_id` matches on both sides.
- Flipped bits in message or signature are rejected by both.

So the browser can verify the publisher's attestation. The ML-DSA path carries
no redesign risk.

**The one difference that would have cost a day later:** noble signs *hedged* by
default — `ml-dsa.js` draws 32 fresh random bytes per signature — while
RustCrypto's `sign_deterministic` uses zero randomness. Both are FIPS 204
compliant and each verifies the other, so verify-only testing passes happily;
only a byte-equality test surfaces it. JS must pass `{ extraEntropy: false }` to
reproduce Rust's bytes.

This does not constrain the design, because ML-DSA signatures never need to be
reproducible: that requirement belongs to the Winternitz path, where re-signing
at a spent position is fatal (D9, `docs/threat-model.md`). Hedged signing is the
safer default and we keep it off the critical path. The gate pins the mode only
so byte-equality can be asserted, which is what catches an encoding drift that
cross-verification would hide.

**Consequence for the codebase:** `publisher_id` now lives in
`pq_core::publisher_id`, not in three places. `crates/pq-core/tests/interop_vectors.rs`
freezes the G2 public key, its `publisher_id`, and the full canonical
`PriceUpdate` encoding as golden vectors, so `cargo test` catches a layout change
without needing node or `ml-dsa` installed.

**Why `gates/g2-mldsa` is its own cargo workspace:** adding `ml-dsa` to the main
workspace would re-resolve `Cargo.lock`, which pins three solana crates to
wincode 0.5.x (D10). Verified after the fact: the main lockfile is unchanged and
`./scripts/check-pins.sh` still passes.

## D14 — G3 passed: the browser can sign vault withdrawals, byte-identically

Gate G3 compiles the Winternitz signer to `wasm32-unknown-unknown` and signs a
`VaultAction` in node. Sixteen checks, all passing, via
`./gates/g3-wasm/run.sh`. `plan.md`'s fallbacks — a TS port of WOTS, or a CLI
signer for PQ withdrawals — are not needed.

The bar was **byte-identical output**, not "both verify". Keccak-256 reaches
`solana-keccak-hasher` through the `sol_keccak256` syscall on SBF and the `sha3`
crate elsewhere, and because salts are derived rather than sampled (D9) the
whole operation is a pure function of `(seed, domain, seq, digest)`. WASM and
native agree on the verifying key, the next key, the digest, the 849-byte
signature, the 186-byte message, *and* the salt trial index — so both targets
walked the same candidate sequence. Native then verifies the WASM signature and
rejects a tampered one.

| | |
|---|---|
| `g3_bg.wasm` | **39 KB** release, after `wasm-opt` |
| Signing | ~9–11 ms |
| Salt trials for the vector | 57 (`MAX_TRIALS` is 4096) |

39 KB ships without lazy-loading. The gate also asserts that signing the same
position twice in WASM is byte-identical, which is the browser-side form of the
write-ahead rule: a user double-clicking *Withdraw* must cause a rebroadcast of
one signature, never two signatures from one one-time key.

**The trap, for whoever adds WASM elsewhere:** `solana-winternitz` gates
`hazmat` behind its `sign` feature, and that feature pulls `getrandom` — so
getrandom must *link* even though this code never calls it. getrandom 0.3
refuses to build for `wasm32-unknown-unknown` unless a backend is named, and the
cargo feature alone is insufficient; it also needs a build-level cfg:

- `features = ["wasm_js"]` under `[target.'cfg(target_arch = "wasm32")'.dependencies]`
- `rustflags = ['--cfg', 'getrandom_backend="wasm_js"']` in `.cargo/config.toml`

Omitting either fails with *"the wasm32-unknown-unknown targets are not
supported by default"*, which does not name the crate at fault.

Tooling: `wasm-pack` 0.13.1 installed to `~/.local/bin` from the GitHub release
tarball. It is not in the repo and not a cargo dependency; `run.sh` prints the
install command if it is missing.

## D15 — `source_ts` means two different things, and only one is attested

For `simple_price` feeds, the signed `source_ts` is CoinGecko's own
`last_updated_at`: a claim by CoinGecko about when it priced the asset.

For `onchain_token` feeds it is **the publisher's read time**, because
`/onchain/simple/networks/solana/token_price/{mint}` returns no timestamp at
all. The signed message cannot tell the two apart, so a consumer reading
`source_ts` on a long-tail feed learns when *we fetched*, not when the price was
formed. The price could be minutes stale upstream and the field would not show
it.

This is not hidden — the attestation carries `coingecko.last_updated_at: null`
for those feeds, so anyone checking can see no upstream timestamp existed. But
the *signed* field looks identical either way, and that asymmetry is worth
stating plainly rather than leaving in a code comment.

Measured while verifying this: CoinGecko's `last_updated_at` for majors
advances roughly every 20 s on the Analyst plan. With
`PUBLISH_INTERVAL_SECS=60`, every pass therefore has genuinely newer data and
the "not newer" skip never fires in normal operation — it exists for a stalled
upstream, which is exactly when it matters.

Options if this becomes load-bearing for the vault's USD cap, which prices
withdrawals off these feeds:

1. Treat `liquidity_usd` as the freshness proxy for long-tail feeds — it comes
   from a separate endpoint and moves with real trading.
2. Carry an explicit `source_ts_is_observation` flag in the signed payload.
   This costs a byte and changes `PRICE_MSG_LEN`, so it is a layout change and
   would need `interop_vectors.rs` and both gates re-run.
3. Restrict the vault's USD cap to feeds that carry a real upstream timestamp.

Option 3 is the cheapest and is the current intent: the cap should price
against SOL/USD, which is a `simple_price` feed.

## D16 — The program keypair was lost once already, and the preflight caught it

Moving the repo to `~/permafrost` excluded `target/`, so
`target/deploy/permafrost-keypair.json` did not come across. The next
`anchor build` regenerated it as `DTaMxdcPpTsft9fNoyEjcHEGwAmiHM5F3biX6DY7SDS5`
— a different program entirely.

Nothing broke, because the preflight check from D12 ran before the deploy and
refused to proceed on the mismatch. The real key was restored from
`keys/program-permafrost.json`, the backup D12 exists to maintain.

Without that check the upgrade would have deployed a *second* program at the
generated address, left `D1vxy…` running the old code, and reported success.
The five live feeds would have kept working against a program nobody was
upgrading any more, and the symptom would have been "the vault instructions are
missing" with no obvious cause.

So: the D12 preflight is not paperwork. Run it before every deploy.

## D17 — Upgrading past the original allocation needs `solana program extend`

The vault took the binary from 139,408 to 203,456 bytes, and a program's data
account is sized at first deploy. `anchor deploy` does not grow it, so the
upgrade would have failed on account size.

```sh
solana program extend <program_id> <additional_bytes> -u devnet -k <authority>
```

Extended by 100,000 bytes (to 239,408) for about 0.26 SOL, leaving ~36 KB of
headroom so the next upgrade does not need this step. Rent is roughly 6,960
lamports per byte, so sizing generously is cheap and sizing exactly is a
guaranteed future interruption.

Verified after the upgrade: the deployed bytes are identical to the local
artifact over the program's length with zero padding beyond it, all five feeds
survived at seq 6, the on-chain IDL now carries all seven instructions and both
account types, and a publish pass still lands.

## D18 — The HTTP API serves only what the chain cannot hold

`plan.md` §7.3 describes the publisher's API as the frontend's data source. Built
that way it would have been a price proxy, and a page reading the current price
from it would be trusting this process rather than a validator — which inverts
the entire point of putting signed prices on chain.

So the API makes no RPC call at all. The split:

| Fact | Source of truth |
|---|---|
| current price, `seq`, `current_key` | the `Feed` account, read by the browser |
| ML-DSA-65 attestation over the signed bytes | this API |
| price history | this API — the chain keeps only the latest |

The attestation is the part that genuinely cannot live on chain: 3,309 bytes of
signature and a 1,952-byte verifying key, against a 1,232-byte transaction
limit. That is the whole reason the service exists.

Two consequences worth recording:

**It holds no key material.** `api::build_state` derives the five feed addresses
from the signer, then drops it. Deriving them needs the seed because a feed's
address commits to its first Winternitz key, but nothing after startup does, so
the serving process cannot sign anything.

**History is compact by default.** A full attestation is ~8.5 KB of hex, so 50
of them is 72 KB on the wire where a chart needs 1.8 KB. `/history` omits the
signatures unless asked with `?full=true`; `/latest` always includes them. Both
measured — see `docs/measurements.md`.

`limit` is clamped to 200. Unbounded, one short query string would ask the
server to read and serialise an entire history file.

### The verifier is the deliverable, not the API

`tools/verify-attestation/` checks a live publisher using `@noble/post-quantum`
and nothing from this repo. Against devnet on 2026-12-09 it ran 42 checks over
all five feeds with no failures.

The check that earns its keep is C3. C2 — "the ML-DSA signature verifies" —
only proves the publisher signed *something*. C3 decodes the 181 signed bytes
by hand against the `pq-core` layout and asserts the feed address, `seq`, price,
exponent and `publish_ts` inside them match the JSON fields served alongside.
A server returning an honest signature next to a dishonest price passes C2 and
fails C3.

C5 is the other one worth having: it walks the history and asserts `seq` runs
consecutively with no repeats. A repeated position is the single unrecoverable
failure in this design, and it is now externally observable rather than only
assumed.

## D19 — The browser package, and what a recovery phrase is

`gates/g3-wasm` proved one function could sign in a browser. `pq-wasm/` is the
shipped package, widened to everything the UI needs: creating a vault,
withdrawing, locking down, and re-verifying a signature locally.

It lives at the repo root, not under `crates/`, because the root `Cargo.toml`
globs `crates/*` — putting it there would pull `wasm-bindgen` and `bip39` into
the program's `Cargo.lock` and break the three pins in D10.

**124 KB of wasm**, 12 exports, built by `./pq-wasm/run.sh`, which is also the
gate: it compiles the crate for `wasm32` and for the host, runs every
deterministic export on both through one shared `parity_report()`, and requires
byte-identical output. One implementation across two compilers, rather than two
harnesses that can drift.

### The phrase is BIP-39 words, not a BIP-39 seed

A 24-word phrase encodes 256 bits of entropy using BIP-39's English wordlist and
its checksum. The checksum is the reason to use the standard at all: a single
mistyped word is rejected instead of deriving a different seed, and a different
seed shows an empty vault, which looks exactly like lost funds.

The *seed* is not BIP-39's. BIP-39 would run PBKDF2-HMAC-SHA512; we use
`pq_core::seed_from_recovery_entropy`, which is
`keccak256("PERMAFROST:RECOVERY-SEED:v1" ‖ entropy)`.

Two reasons. The project keeps one hash family, so rule 8 in `CLAUDE.md` holds
where it matters — SHA-256 now appears only inside BIP-39's own phrase
encoding, never in a signed layout or a digest, and the rule has been reworded
to say so. And the phrase must not look like a working wallet seed: restoring it
in a wallet would derive an unrelated Ed25519 key and show nothing, so matching
BIP-39's seed derivation would promise an interoperability that does not exist.
Standardness buys nothing for recovery either — the WOTS key derivation is
ours regardless, so the words alone never recover funds without this code.

### A payload decoder, in the crate that owns the layout

The oracle page shows `liquidity_usd`, `source_ts` and the next key root. None
are stored in an `Attestation`; all three are inside the signed payload. So
`pq_core::decode_price_update` reads them back, and `GET /feeds/:id/latest` now
serves **every scalar decoded from `payload_hex`** rather than from fields
stored beside it.

That makes the C3 failure in D18 — an honest signature served next to a
dishonest price — unrepresentable rather than merely detectable. A payload that
cannot be decoded is a 500 naming the feed and seq, not a guess from the stored
scalars.

### Proven on devnet, before any frontend existed

`VAULT_WOTS_SEED_HEX` lets the CLI sign as a browser user would. With a phrase
generated in node through the wasm build:

| Step | Result |
|---|---|
| wasm `vault_key_at(seed, domain, 0)` | `e9ce04f7c7d9…` |
| CLI `vault address` from the same seed | **identical** |
| `open_vault` on devnet | `A3VNMaqsBKwonXeT5sKKmGa3rp7wok6mQbAcA2mkAbYc`, 358 B |
| `deposit` 0.2 SOL | confirmed |
| `withdraw_pq` 0.05 SOL | confirmed, 1,158 B, key rotated to seq 1 |
| wasm `vault_key_at(seed, domain, 1)` | `7451b7892e0f…`, equal to the vault's new on-chain `current_key` |

That last row is the one worth having: the browser can read a vault's `seq`,
derive the key the chain is actually expecting, and sign at it. The whole
quantum-safe path works from a phrase typed into a page.

## D20 — The CoinGecko proxy belongs on the API, not in the Next.js app

`plan.md` §8.1 says to call CoinGecko through a Next.js API route so the key
never reaches the browser. The key does need a server, but that server should be
this one. `GET /scan?mints=<csv>&ids=<csv>` prices a wallet's holdings; the page
reads balances from a validator itself and sends only the mint list.

Four reasons it sits here:

**The frontend then holds no secret at all.** A Next route would put the
CoinGecko key in the app's deployment environment. Here it stays in the one
process that already has it, and the app can even be a static export.

**The exact-decimal client already exists and is tested.** Reimplementing it in
TypeScript is precisely where `f64` creeps back in, and the scanner's own table
is full of the values that expose it — ACT came back as
`0.0116507862434338132175106258879081288880216776`. Prices go through
`pq_core::parse_decimal_price`, so a scanner price and a signed price are the
same number.

**One place to protect the oracle's quota.** The scanner is the hook page and
the publisher shares the API key. `UpstreamBudget` caps `/scan` at 40 upstream
calls a minute and **refuses** rather than queueing — queueing would put the
publisher's own calls behind a burst of scans, and a stale feed looks like an
oracle bug while a busy scanner looks like a busy scanner.

**CORS, retry and backoff are already solved** in `Client::get`.

The cost: the UI now depends on this service for the scanner, not just for
attestations. On devnet both run together, so that is acceptable — but it is a
real coupling and worth knowing before deployment.

### The metadata endpoint truncates its own prices

Two batched endpoints are needed, and reading the wrong field loses digits:

| Endpoint | Use it for |
|---|---|
| `/onchain/simple/networks/solana/token_price/{csv}` | prices, full precision |
| `/onchain/networks/solana/tokens/multi/{csv}` | symbol, name, decimals, reserve |

The metadata endpoint also returns `price_usd`, **truncated to ten decimal
places**. Measured on 2026-12-09: SPCX was `138.4445969291` there against
`138.44459692913464236367630053029229777680748` from the price endpoint. So
`TokenInfo` has no price field at all — the type makes the mistake impossible
rather than relying on a comment.

### An unpriced balance is not a zero balance

A mint CoinGecko cannot price is dropped from the price map and listed in
`unpriced`, never defaulted to 0. A zero would render as a worthless token; the
scanner has to say "no market data", because an unpriced balance is still
exposed to whoever breaks the key. Likewise a malformed upstream body is an
error, not an empty result: reporting a wallet as holding nothing priceable is
indistinguishable from reporting it as safe.

Verified live against four mints and one id: 3 upstream calls, wrapped SOL
priced with 9 decimals and $16.06B reserve, a bogus mint returned with
`priced_by: "none"`, and path-traversal, over-limit and whitespace inputs all
refused with 400 before any upstream call.

## D21 — The oracle page, and the check that was nearly decorative

`app/` is Next.js 15 with the app router. `/oracle` is wired end to end; `/` and
`/vault` render their shell and state what is missing.

Two deviations from `plan.md` §8, both deliberate:

**No Tailwind.** The design canvas is inline-styled, so those styles transfer
into JSX almost unchanged. Rewriting them as utility classes would have cost
hours and risked drifting from the design, which is the spec. Tokens live in
`globals.css` as custom properties so no page hardcodes a hex twice.

**No Solana SDK on the oracle page.** It needs one account type. `src/lib/chain.ts`
reads and decodes the `Feed` account with plain `fetch` over JSON-RPC. The point
of reading from a validator rather than our own API is trust; a dependency would
not make it any truer.

**wasm is fetched, not bundled.** `public/pq/` is served as a static asset and
`init()` is given its URL. wasm-pack's bundler target needs per-bundler setup
that differs between webpack and Turbopack, and Next switches between them; a
static fetch behaves identically under both. Measured: 124,364 bytes served as
`application/wasm`, and `/oracle` is 125 kB of first-load JS without it.

### Who checks what, and why it is split that way

| Check | Whose code |
|---|---|
| ML-DSA-65 signature | `@noble/post-quantum` — independent of the Rust signer |
| `publisher_id` | `@noble/hashes` keccak, against the feed account |
| signed bytes vs the chain | this repo's TS decoder, a third implementation |
| Winternitz signature | `pq-wasm`, because nothing third-party implements it |

Verifying our own signature with our own code would prove very little, so the
two checks that can use foreign implementations do.

The Winternitz check needs the key that *signed* the update, and the chain has
already rotated past it. It is the `next_key` the **previous** attestation
committed to, so the page fetches two history records to get it. That is also
why the rotation strip can show three keys.

### The finding

`npm run verify:live` imports the page's own `verifyAttestation` and runs it
against live data in node. Its first run reported 45 of 50 checks passing, with
the same failure on all five feeds: **flipping a byte of the price did not break
the chain comparison.**

The check compared the domain, the feed address, `seq` and the rotated key — and
not the price. Those are all the fields a tampered *price* leaves untouched. So
the tamper toggle would have shown ML-DSA failing in red next to a green "the
program accepted this" badge, beside a forged number. The one demo on the page
whose job is to show a forgery being caught would have half-endorsed it.

It now compares every field the program stores: price, exponent, liquidity, both
timestamps, `seq` and the committed key. The check went from "the rotation looks
right" to "the program accepted exactly these bytes", which is what the badge
claims. 45 of 45 after the fix, across all five feeds.

Worth recording because the honest path was green throughout. Only testing the
*dishonest* path found it — a verifier that cannot fail is not a verifier.

---

## D22 — The scanner reads two clusters, and the obvious RPC call is the wrong one

### Balances come from mainnet, prices from the API, program stays on devnet

The scanner's job is to put a dollar figure on what one Ed25519 key controls.
That figure needs prices, CoinGecko prices **mainnet** mints, and the program is
deployed to devnet. A scanner pointed at devnet would price every holding at
nothing — strictly worse than reporting nothing at all, because it looks like an
answer.

So `rpc()` in `app/src/lib/chain.ts` takes the endpoint as a parameter rather
than reading a constant: feeds and vaults from devnet, wallet balances from
mainnet via `NEXT_PUBLIC_SCAN_RPC_URL`. The footer names which cluster each
number came from, so nobody reads the vault as live on mainnet.

The public endpoint is the default and answers a few requests before returning
`403 Access forbidden`. The page translates that into a sentence naming the
setting to change, because a bare 403 looks like a bug in the page.

### `jsonParsed` loses the wallets that matter most

`getTokenAccountsByOwner` with `encoding: jsonParsed` is the call every tutorial
uses. On a wallet with a few thousand token accounts the response is large
enough that the RPC refuses it outright — `IMAX response size limit exceeded` —
and returns **nothing**. Not a truncated list: no list.

Measured on a 2,421-account wallet: `jsonParsed` failed, and `base64` with
`dataSlice: {offset: 0, length: 72}` returned all 2,421. An SPL token account
holds its mint at offset 0 and its amount at 64, and Token-2022 accounts share
that layout before their extensions, so 72 bytes is the whole of what a scanner
needs.

The cost is `decimals`, which lives on the mint account. `readMintDecimals`
reads it from the chain — offset 44 of an SPL Mint, after the 36-byte authority
option and the 8-byte supply — in batches of 100 mints, five requests at a time.
A 2,620-mint wallet resolves in about 4 s.

Taking `decimals` from CoinGecko's metadata instead would have been less code
and two kinds of worse: it has no answer for an unpriced mint, and a
disagreement would shift every value in the table by a power of ten.
`verify:scan` now asserts the two agree wherever both know — 15 mints on the
example wallet.

### Integer arithmetic, for a narrower reason than the oracle's

`crates/pq-core` forbids `f64` because a signed price must be reproducible.
These figures are only displayed, so that rule does not strictly apply, and the
first version of the test claimed floats would get a long-tail holding wrong.
They do not. For an ordinary wallet a double agrees exactly.

What is true is narrower and still decisive. `number` holds integers exactly to
2^53: a raw balance passes that at ten million units of a nine-decimal token,
and a micro-dollar total passes it at about $9.01bn, where a double is off by
thousands of micro-dollars. `lib/money.ts` is `bigint` so that nothing has to
know where the line is. The test now asserts those two boundaries by name
instead of a general claim about floating point — a test that asserts something
flattering and untrue is worth less than no test.

A hand-computed expectation in that test was also simply wrong: 3,102.917104
SPCX at $138.427283 is $429,528.384080948432, not the $429,527.46 I multiplied
out. The code was right and the test was wrong, which is the better way round,
but only because something checked.

### `buildRows` lives in a lib, not in the component

The row list and the total started inside `page.tsx`, which meant the
verification script re-derived them — the D21 mistake, one layer up: a check
that re-implements its subject agrees with itself whatever either one does.
They moved to `lib/exposure.ts`, and `verify:scan` calls what the browser calls.

That bought the two checks that bite. Building rows from an **empty** price map
must total `$0.00` with every row marked unpriced — a scanner that invents a
number when pricing fails is worse than one that fails visibly. And halving
every price must halve the total, which proves the figure on screen depends on
the price that was served. Halving a decimal is exact: multiply the mantissa by
five, drop the exponent one place.

`not-attempted` is a third pricing state beside `none`. A holding past the
60-mint cap is not unpriced — nothing asked. Labelling it "no price" would claim
CoinGecko answered when it was never consulted.

48 checks, all passing, on a wallet holding SOL, USDC, RENDER, SPCX and four
tokenised equities — 17 rows, 14 priced, one deliberately unpriceable.

---

## D23 — The vault page, and testing a one-time signature more than once

### Simulation is how you test a scheme you can only use once

A Winternitz key signs once. Sending a real `withdraw_pq` to check the client
spends the key at that position and rotates the vault, so the next test needs a
new position — and a *failed* test has still burned one. That makes the obvious
approach, send and inspect, actively hostile to iteration.

`simulateTransaction` with `sigVerify: false` and `replaceRecentBlockhash: true`
executes the real program against real account state and returns its logs and
compute cost, and **commits nothing**. The one-time key survives. So
`app/scripts/verify-vault.mts` simulates all five instructions, repeatedly,
including every way they should fail.

That is the whole devnet half of the test. A wrong discriminator, a wrong
account order, a wrong signed message or a wrong key position all fail there,
against the program itself, for free.

### Two clients, byte-identical wire format

The page's `withdraw_pq` serialises to **1,190 bytes** and its `lockdown` to
**1,149**. Those are the exact figures `docs/measurements.md` recorded from real
devnet transactions sent by the Rust client in `services/oracle-publisher`.
The test asserts them as constants, so either client drifting is a failure.

The vault address agreed too, which is a better check than it looks: the
TypeScript client derived `H7MjbCh…` from the seed hash, and the Rust client —
asked independently to open a vault for the same policy — created the account at
that address. The seed hash itself comes from `pq_core` through wasm, so what
was really being tested is the PDA bump search and the policy encoding.

(D5's table estimates `withdraw_pq` at 947 B of data and 1,223 B on the wire;
the real figures are 914 and 1,190, which is what `measurements.md` records from
devnet. The estimate was never corrected. The headroom is 42 bytes, not 9, so a
third account would still fit — barely — and a fourth would not.)

### A negative test that accepts any error is not a test

The first run of the honest PQ withdrawal failed with custom error 6016,
`MathOverflow`. Not a client bug: the freshly opened vault held only 708,125
lamports, less than the 1,000,000 being withdrawn, and `checked_sub` refused.

The important part is what that implies about the *other* tests. An empty vault
refuses **every** withdrawal, so "raising the amount after signing is refused"
and "redirecting the destination is refused" were both passing — and would have
kept passing with signature verification deleted entirely. They asserted
`err !== null`, which an empty vault satisfies for free.

Each one now asserts its own error code: `InvalidSignature` (6001) for a
tampered amount or destination, `InvalidSeq` (6000) for the wrong key position.
The honest path is asserted to produce no error at all, and a `MathOverflow` or
`RentFloor` there now reports "the test vault is empty, deposit and re-run"
rather than failing as if the client were wrong.

This is the third time in this project that a test passed for the wrong reason
(D21, D22). The pattern is the same each time: the assertion was weaker than the
claim it was standing in for.

### T6 is a refusal, not a check

`signPqAction` derives the key for the vault's on-chain `seq` and **refuses to
sign** unless it equals the key the vault holds. Signing anyway would spend a
position the chain rejects — the signature is wasted *and* the real key for that
position is now public, which is the one failure mode a one-time scheme cannot
absorb. The test drives it with a phrase that controls nothing and asserts the
refusal names the position.

### The cap arithmetic went into wasm rather than TypeScript

The hot path's "this spends $X of your $Y" needs `pq_core::usd_e6_for_lamports`.
Re-implementing it in TypeScript would have been twenty lines, and the user
would have met the disagreement as a `DailyLimitExceeded` on a withdrawal the
page had just called affordable. It is now a `pq-wasm` export, covered by the
byte-equality parity gate, so there is one implementation and the page shows the
figure the program charges. It rounds up: dust is never free.

### SHA-256, for the second and last time

The browser keeps the recovery seed encrypted under AES-GCM with a PBKDF2 key,
600,000 rounds, which is OWASP's floor. WebCrypto's PBKDF2 offers only the SHA
family, and a password KDF has to run in native code to be slow enough to
matter. This is local encryption of a file at rest, not a signed layout, so the
exception is the same narrow shape as BIP-39's own checksum.

A wrong password fails AES-GCM's authentication tag rather than returning
different bytes — which matters more here than usual, because bytes that were
merely *different* would derive a different key chain and sign at a position the
vault rejects.

The stored copy is deliberately not a backup. Clearing site data takes it, so
the create flow will not open a vault until the 24 words have been displayed and
confirmed written down.

### web3.js, pinned and quarantined

`@solana/web3.js@1.98.4`, imported lazily inside the functions that need it, for
exactly two jobs: the PDA bump search, which needs an off-curve test, and legacy
message serialisation. Both are easy to get subtly and silently wrong.

Reads stay on the plain JSON-RPC in `chain.ts`, and nothing constructs a
`Connection` — so the websocket and JSON-RPC stack that carries its `npm audit`
advisories (`jayson`, `stream-json`, `uuid`) is never reached, and `/vault`'s
first load is 128 kB rather than 230. Transaction size is measured by
serialising the real wire format, not computed from a formula: a formula is one
assumption about the format away from being wrong in the direction that drops
packets.

63 checks, all passing. 156 across the three frontend scripts.

## D24 — "Superseded" is not "forged", and a suite that waits for luck proves nothing

### The oracle page accused the publisher of forgery for doing its job

The page's strongest check compares an attestation to the feed account it
should have produced: after an update at position N the program stores
`seq = N + 1` and the key that payload committed to. The check asserted
`feed.seq === decoded.seq + 1` and, on anything else, reported **"The signed
bytes do not match the feed account"** — listing a mismatched key, a differing
price and a changed timestamp.

That equality is a stronger claim than the one the page can support. It means
*this attestation is the most recent the chain accepted*, not *the chain
accepted these bytes*. The publisher records an attestation only after its
transaction confirms, so between a landed update and its record the account is
legitimately one position ahead of the newest attestation on offer. The page
then showed its own oracle failing verification, in a project whose entire
claim is that you can check the thing yourself.

The honest comparison has three outcomes, not two:

| Account vs `decoded.seq + 1` | Meaning | Reported |
|---|---|---|
| equal | the account should describe exactly these bytes | pass, or a real failure if any field differs |
| ahead | the chain has published past this payload | **superseded** — neutral, not a failure |
| behind | these bytes claim a position never reached | failure |

`Check` gained a `state` of `pass | fail | stale`, rendered as a dash in muted
grey rather than an orange cross. `ok` stays false for a superseded check,
because it genuinely confirmed nothing — but it no longer says the bytes
disagree, since they do not.

A wrong domain or a wrong feed address is still a failure whatever position the
account is at, so those two are checked before the position at all.

### The window is real, and it was the suite that found it

`verify:live` reported 1 failure in 3 of 4 consecutive runs, on different feeds
each time, always with the account exactly one round ahead. Not a rare race: a
systematic window the suite sampled often because it walks the same five feeds
at roughly the pace the publisher does.

The suite now re-samples up to three times when it sees a superseded
comparison, and reports rather than counts one that persists.

### The part worth keeping

Re-sampling made the suite pass five times running — with **zero** re-samples
needed. The new branch had not executed once. A green suite whose fix never
ran is the same false confidence as the self-referential total in
[D22](#d22--the-scanner-reads-two-clusters-and-the-obvious-rpc-call-is-the-wrong-one)
and the empty-vault `MathOverflow` in
[D23](#d23--the-vault-page-and-testing-a-one-time-signature-more-than-once):
three separate times a test has passed for a reason unrelated to the claim it
stood for.

So the three outcomes are now **constructed** from a real attestation and a
real account — seq + 1, seq - 1, and the right seq with a changed price — and
asserted directly, including that a superseded message does not contain the
words "do not match". Six checks that need no timing luck. `verify:live` went
from 45 to 51.

---

## D25 — A BigInt literal that only breaks `next build`, and what it cost to find

D24's fix added one line to `app/src/lib/attestation.ts`:

```ts
const expected = decoded.seq + 1n;
```

`decoded.seq` is a `bigint` from `getBigUint64`, so this is bigint + bigint. It
typechecks, it runs correctly under `next dev`, it passes 57 checks in
`verify:live`, and it renders correctly under both the development and
production React server renderers when the page is rendered directly.

It also makes `next build` fail:

```
✓ Compiled successfully
  Collecting page data ...
[TypeError: Cannot mix BigInt and other types, use explicit conversions]
```

No stack, no file, no line. Writing `BigInt(1)` instead of `1n` — the same
value, the same type — builds clean. Something in the production pipeline tries
to fold the literal; the vault page's own `chain.vault.seq + 1n` is untouched by
it, so the trigger is narrower than "BigInt literals".

### Why this took so long to find

Everything that normally localises an error failed:

- The error has no stack. It is not logged through `console.error` in Next's
  build entry, and patching Next's build worker to print stacks produced
  nothing, so it is not crossing the worker boundary either.
- `loadComponents` and `isPageStatic` — the two things "Collecting page data"
  calls — both succeed when called in-process against the built output.
- Importing the built server bundle for the route succeeds.
- Rendering the page component directly with `renderToStaticMarkup` succeeds
  under `NODE_ENV=development` and `NODE_ENV=production`.
- `export const dynamic = 'force-dynamic'` does not help, in the page or in a
  server wrapper around it: the failure is before prerendering.

What did work was bisection, in two stages. First by file, against the last
commit known to build (`a74f664`, verified by a fresh-clone test): old page +
new `attestation.ts` fails, new page + old `attestation.ts` passes. Then by
line, down to the single expression.

The lesson is the one worth keeping: **`next dev`, `tsc`, every test, and a
direct React render can all pass on code that cannot be built for production.**
`npm run build` is not a formality after a frontend change, and the fresh-clone
check that caught the exec-bit bug would have caught this one too, had it been
re-run after D24 rather than before it.

The `BigInt(1)` carries a comment saying not to simplify it back, because the
next reader will otherwise do exactly that and get an error with nothing in it
pointing here.
