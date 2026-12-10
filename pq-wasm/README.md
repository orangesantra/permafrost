# pq-wasm

Permafrost's browser client: Winternitz signing and vault key derivation,
compiled to `wasm32-unknown-unknown`.

The vault's quantum-safe path is authorised by a one-time signature, not by the
wallet. Phantom pays the fee; it cannot change what was signed and never sees
the key. So the signing happens in the page.

## Build

```sh
./pq-wasm/run.sh      # builds pkg/ and checks it against native Rust
```

`pkg/` is gitignored. `run.sh` is also the gate: it builds the same crate for
`wasm32` and for the host, runs every deterministic export on both through one
shared `parity_report()`, and requires the output to be **byte-identical**.
"Both verify" is not the bar — the digest goes through Keccak-256, and
`solana-keccak-hasher` uses a different implementation per target.

Import it from the app:

```ts
import init, * as pq from '../pq-wasm/pkg/pq_wasm.js';
await init();                      // client-side only; use a dynamic import
```

## The rule that matters

**A Winternitz key signs exactly once.** `seq` is the key position, and the
vault's on-chain `seq` is the only authority on what it currently is. Read it,
sign at it, never reuse it. Two signatures from one position let anyone forge a
third.

So: fetch the vault account, take its `seq`, pass that. Never cache it, never
increment it locally.

## Exports

Bytes cross as unprefixed hex and integers as decimal **strings**, so a `u64`
cannot be silently truncated through a JS number.

### Creating a vault

| Function | Returns |
|---|---|
| `generate_recovery_phrase()` | 24 words, from `crypto.getRandomValues` |
| `recovery_phrase_to_seed(phrase)` | 32-byte seed, hex |
| `vault_domain(label)` | 32-byte KDF domain, hex |
| `vault_key_at(seed, domain, seq)` | verifying key at that position, hex (41 bytes) |
| `vault_seed_hash(key0, owner, feed, daily_limit_usd_e6)` | 32-byte PDA seed, hex |
| `vault_seed_prefix()` | `"vault"` |

The address is then `findProgramAddressSync([Buffer.from(prefix), Buffer.from(seedHash,'hex')], programId)`.
The policy is inside the address, so nobody can occupy it first with different
settings.

`recovery_phrase_to_seed` rejects a mistyped word through the BIP-39 checksum
rather than deriving a different seed — which would show an empty vault and look
like lost funds.

> **One phrase, one vault.** A phrase plus a domain is one key chain. To derive
> two vaults from one phrase they **must** use different labels, or signing
> either one forges the other. The create flow generates a fresh phrase per
> vault and passes `vault_domain("")`.

### Spending

| Function | Returns |
|---|---|
| `sign_withdraw_sol_json(seed, domain, program_id, vault, seq, amount, destination)` | JSON |
| `sign_lockdown_json(seed, domain, program_id, vault, seq)` | JSON |

Both return `{verifying_key, next_key, digest, signature, trial, message}`, all
hex except `trial`. `message` is the canonical signed bytes; `signature` is what
the instruction takes.

Lockdown is signed with amount 0 and a zero destination, and both are covered by
the signature, so it can never be replayed as a withdrawal.

### Verifying

| Function | Returns |
|---|---|
| `wots_verify(key, digest, signature)` | `boolean` |
| `keccak256(data)` | 32-byte hash, hex |
| `usd_e6_for_lamports(lamports, price, expo)` | USD x 1e6, as a decimal string |
| `build_info()` | target, version and the lengths to budget against |

`wots_verify` is the same check the program runs, so the oracle page's tamper
toggle shows the chain's own rejection rather than a simulated one. The digest a
signature covers is `keccak256(payload)`.

`usd_e6_for_lamports` is the hot key's cap arithmetic — `pq_core`'s function, so
the figure the vault page shows as "this spends $X of your $Y" is the figure the
program charges. A TypeScript copy would disagree somewhere, and the user would
meet the disagreement as a `DailyLimitExceeded` on a withdrawal the page had
just called affordable. It rounds up, so dust is never free.

## What is not here

ML-DSA verification. The browser does that with `@noble/post-quantum`, an
implementation independent of the signer — see `gates/g2-mldsa` and
`tools/verify-attestation`. Checking an attestation with our own code would
prove much less.
