# Permafrost — instructions for Claude

Quantum-safe price oracle (CoinGecko → Winternitz + ML-DSA signed feeds) and a
hybrid migration vault on Solana devnet.

**Read `docs/decisions.md` before `plan.md`.** `plan.md` is the design intent,
but nine of its technical assumptions were disproved by measurement on Day 1.
`docs/decisions.md` records what replaced them and why. Where the two conflict,
`docs/decisions.md` wins.

## Non-negotiable rules

1. **All signed byte layouts live only in `crates/pq-core`.** The program, the
   publisher and the browser (via WASM) all build messages through it. Never
   re-implement an encoding anywhere else — a signer/verifier mismatch is
   unfixable at runtime.
2. **Winternitz keys are one-time.** Never write code that signs twice at the
   same position. The on-chain `seq` *is* the key position; there is no local
   counter. Follow `plan.md` §5.2: write-ahead before broadcast, and on failure
   rebroadcast the *same* signed payload with a fresh blockhash — never re-sign.
3. **Never route a signed price through `f64`.** Use
   `pq_core::parse_decimal_price` on the decimal string.
4. **Respect the account budget.** `update_price` takes only the feed account;
   `withdraw_pq` takes exactly vault + destination. Each extra account key costs
   33 bytes and there are 47 and 82 bytes of slack respectively (measured by
   tests F8 and V10; subtract ~41 for a ComputeBudget instruction). Adding an
   account will silently break the instruction at runtime, not at compile time.
   If you need room, use a v0 transaction with an address lookup table.
5. **Every new instruction needs LiteSVM tests**: happy path, plus one test per
   error, plus a transaction-size assertion against 1,232 bytes.
6. **Checked math only** (`u128` for USD/lamport arithmetic). `overflow-checks`
   is on in release; do not turn it off.
7. **Never read or print `.env` or `keys/`.** Config comes from env vars.
8. Keccak-256 is the project hash for **every signed layout, digest and
   derivation**, via `solana-keccak-hasher`. Do not introduce SHA-256 there.
   Two exceptions, both narrow and both forced from outside: BIP-39's own
   phrase checksum in `pq-wasm`, which is SHA-256 by specification and whose
   seed is still Keccak (D19); and WebCrypto's PBKDF2 in
   `app/src/lib/vaultStore.ts`, which offers only the SHA family and guards a
   local file at rest rather than a signed layout (D23). Anchor's instruction
   discriminators are SHA-256 too, but those are Anchor's wire format, not
   ours.

## Toolchain

Anchor **1.2.2** (`avm use 1.2.2`), platform-tools v2.3.3, SBPF v3, host rustc
pinned to 1.89.0 by `rust-toolchain.toml`. **Anchor 0.31.x cannot build this
project** — it pins rustc 1.84 and `solana-winternitz` is edition 2024.

Build the program with `anchor build`, never a bare `cargo build-sbf`. The
latter resolves to the cargo bundled with whichever platform-tools is first on
`PATH` (1.84.0 here) and fails with *"requires the Cargo feature called
`edition2024`"* — while leaving the previous `permafrost.so` in place, so a
hash check on the artifact looks like "nothing changed" rather than "no build
happened".

## Commands

```sh
anchor build                                    # build program + IDL
cargo test -p pq-core                           # layout and price-parser tests
cargo test -p permafrost --test test_feed -- --nocapture   # feed tests + measurements
cargo fmt && cargo clippy -- -D warnings

cargo run --manifest-path services/oracle-publisher/Cargo.toml -- serve  # HTTP API
./pq-wasm/run.sh                                # build + gate the browser package
```

The API serves `/feeds`, `/feeds/{address|slug}/latest`,
`/feeds/{..}/history?limit=50[&full=true]`, `/health` and
`/scan?mints=<csv>&ids=<csv>`. It makes **no Solana RPC call**: the browser
reads price, `seq` and `current_key` from the feed account itself, and the API
supplies only what cannot fit on chain — the ML-DSA attestation and the history.
`/scan` is the CoinGecko proxy, so the key never reaches the browser. Run it
from the repo root — it reads `services/oracle-publisher/feeds.toml` by a path
relative to the root, and `cd`-ing in first fails on a missing file
(`docs/decisions.md` D18, D20).

Run before finishing any task:

```sh
cargo fmt && cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                           # 63 tests
(cd services/oracle-publisher && cargo test)     # 82 more; a separate
                                                 # workspace, so the line
                                                 # above does not reach it
anchor build
```

## The frontend

`app/` is Next.js 15, app router, inline styles over the tokens in
`globals.css`. `/` (scanner) and `/oracle` are wired end to end; `/vault` is a
placeholder. `app/README.md` has the detail; the rules that matter here:

```sh
cd app && npm run typecheck && npm run build   # the gates; there is no eslint config
npm run verify:live     # the oracle page's own checks, against live data
npm run verify:scan     # the scanner's arithmetic and both of its data sources
VERIFY_FEE_PAYER=<funded devnet address> npm run verify:vault
npm run wasm            # rebuild pq-wasm into public/pq/ (also runs its gate)
npm run wasm:node       # the node target, needed by verify:live and verify:vault
```

Both verify scripts **import what the page runs** — `verifyAttestation`,
`buildRows` — rather than re-implementing it. Keep it that way: a check that
re-derives its subject agrees with itself whatever either one does, which is how
D21 and D22 each nearly shipped a green badge over a wrong number.

Two clusters, deliberately: the program is on devnet, and the scanner reads
wallet balances from **mainnet**, because CoinGecko prices mainnet mints. So
`rpc()` in `src/lib/chain.ts` takes its endpoint as a parameter. Do not collapse
them back into one constant.

Never use `jsonParsed` for `getTokenAccountsByOwner`. It returns *nothing* on
wallets with a few thousand token accounts. See D22.

`verify:vault` **simulates** every vault instruction against devnet rather than
sending it, so the one-time Winternitz keys are never consumed and the negative
cases can be re-run. Assert the specific error code, never just "an error": an
empty vault refuses every withdrawal with `MathOverflow`, so a loose assertion
would pass with signature verification removed. `@solana/web3.js` is pinned at
1.98.4, imported lazily, and used only for the PDA bump search and message
serialisation — never for reads, and never as a `Connection`.

## Deploying

Program ID is `D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD`, devnet.

Before any deploy, assert the keypair matches the compiled-in ID:

```sh
test "$(solana-keygen pubkey target/deploy/permafrost-keypair.json)" \
  = "$(grep -oP 'declare_id!\("\K[^"]+' programs/permafrost/src/lib.rs)"
```

A mismatch is **not** a build error — it compiles, deploys, then fails every
instruction at runtime with `DeclaredProgramIdMismatch`. Worse, `anchor deploy`
will happily publish a *second* program at the generated address and report
success, leaving the real one running old code. This has already happened once
(`docs/decisions.md` D16); the check caught it.

If the binary has grown past the on-chain allocation, `anchor deploy` fails on
account size. Extend first:

```sh
solana program extend D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD <bytes> \
  -u devnet -k keys/relayer.json
``` The upgrade keypair is
backed up at `keys/program-permafrost.json` because `cargo clean` deletes
`target/deploy/`; see `docs/decisions.md` D12.

## Cross-language gates

Three implementations share the layouts in `pq-core`: the program, the publisher
and the browser. Two gates hold the non-Rust ones to byte-equality, and both
live outside the cargo workspace so their dependencies cannot re-resolve the
program's `Cargo.lock`:

```sh
./gates/g2-mldsa/run.sh    # ML-DSA-65: Rust `ml-dsa` vs @noble/post-quantum
./gates/g3-wasm/run.sh     # Winternitz signing: wasm32 vs native
```

They need node and `wasm-pack`, so they are not part of `cargo test`.

The browser's own half is `pq-wasm/`, built and gated by `./pq-wasm/run.sh`,
which requires its wasm32 output to be byte-identical to native. See
`pq-wasm/README.md` for the export list and the one-time-key rule.

A third gate checks the running service rather than a layout. It uses
`@noble/post-quantum` and imports nothing from this repo, so it is the check a
reviewer who does not trust the repo can run:

```sh
cargo run --manifest-path services/oracle-publisher/Cargo.toml -- serve  # API_BIND, default 127.0.0.1:8080
cd tools/verify-attestation && npm install && node verify-attestation.mjs http://127.0.0.1:8080
```

It decodes the 181 signed bytes by hand and asserts they agree with the JSON
served beside them. If you change a signed layout, update that decoder too — it
is deliberately a second implementation, and it failing is the signal.
`crates/pq-core/tests/interop_vectors.rs` freezes their key vectors — the
canonical `PriceUpdate` encoding and `publisher_id` — where every build sees
them. If you change a signed layout, that test fails first; run the gates next.

## Adding a dependency

The root `Cargo.lock` pins a graph that anchor-lang 1.2.2 and LiteSVM 0.15 both
accept, built on **wincode 0.5.x**. Three crates moved to wincode 0.6.x in later
releases and must stay pinned:

| Crate | Pin | Drifts to |
|---|---|---|
| `solana-address` | **2.6.1** | 2.7.0+ (wincode ^0.6) |
| `solana-instruction` | **3.4.0** | 3.5.1 (pulls `solana-instruction-v4`) |
| `solana-pubkey` | **4.2.0** | 4.4.0 (needs address ^2.8) |

If any drifts up, `solana-system-interface` gets an `Address` whose wincode
traits come from the other version and the **IDL build** fails with ~28
`trait bound 'Address: SchemaRead' is not satisfied` errors — after a full
compile, so the feedback is slow and the message does not name the cause.

**Do not run a bare `cargo update`.** Run `./scripts/check-pins.sh` before
trusting a build. Add only dependencies you actually use, and prefer enabling a
*feature* on a crate already in the graph over introducing a new version.

## Review these yourself

Signer checks, PDA seeds and bumps, lamport arithmetic, and anything touching
key positions. That is where the real risk is.
