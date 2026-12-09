# Gate G3 — Winternitz signing in the browser

The vault's quantum-safe withdrawal path needs the owner to sign a
`VaultAction` with a one-time Winternitz key. If that cannot happen in the
browser, `plan.md`'s fallback is a CLI signer — which means the demo asks a
judge to run a terminal command mid-flow. So this gate compiles the signer to
`wasm32-unknown-unknown` and holds it to a strict bar.

```sh
./gates/g3-wasm/run.sh
```

## The bar is byte-identical, not "both verify"

The signed digest runs through Keccak-256, and `solana-keccak-hasher` implements
that with the `sol_keccak256` syscall on SBF and the `sha3` crate everywhere
else. The salt is derived, not sampled (`docs/decisions.md` D9), so the whole
signing operation is a pure function of `(seed, domain, seq, digest)` — which
means the browser and the publisher must produce *the same bytes*, and anything
less is a latent signer/verifier split.

| | Property |
|---|---|
| — | `build_target()` reports `wasm32`, so the gate is not accidentally testing native |
| 1 | `verifying_key`, `next_key`, `digest`, `signature`, `message` all match native byte for byte |
| 2 | The salt trial index matches, so both targets walked the same candidates |
| 3 | Sizes hold: key 41 B, signature 849 B, vault message 186 B |
| 4 | Signing the same position twice in WASM is byte-identical |
| 5 | A different amount gives a different signature, but the same position gives the same key |
| 6 | Native verifies the WASM-produced signature |
| 7 | Native rejects a tampered signature, and a mismatched digest |

Check 4 matters beyond interop: it is the browser-side version of the
write-ahead discipline. A user who double-clicks *Withdraw* must produce a
rebroadcast of one signature, never two signatures from one one-time key.

## Measured

| | |
|---|---|
| `g3_bg.wasm` | **39 KB** (release, `wasm-opt`) |
| Signing time | ~9 ms in node |
| Salt trials needed | 57 for this vector |

39 KB is small enough to ship without lazy-loading. The trial count is a
reminder that the DKKW25 target-sum construction retries until a salt lands:
tens of attempts is normal, and `MAX_TRIALS` is 4096.

## The getrandom trap

`solana-winternitz` gates its `hazmat` module behind the `sign` feature, and
that feature pulls `getrandom` — so it must *link* even though we never call it.
getrandom 0.3 refuses to build for `wasm32-unknown-unknown` unless a backend is
named, and a cargo feature alone is not enough; it also needs a build-level cfg.
Both halves are here:

- `rust/Cargo.toml` — `getrandom = { version = "0.3", features = ["wasm_js"] }`,
  under `[target.'cfg(target_arch = "wasm32")'.dependencies]`
- `rust/.cargo/config.toml` — `rustflags = ['--cfg', 'getrandom_backend="wasm_js"']`

Omit either and the build fails with *"the wasm32-unknown-unknown targets are
not supported by default"*, which does not name the dependency responsible.

## Why this crate is its own workspace

`rust/Cargo.toml` declares an empty `[workspace]` so it resolves its own
`Cargo.lock`, exactly as `../g2-mldsa` does. The program's lockfile pins three
solana crates to wincode 0.5.x; `wasm-bindgen` and `getrandom` must not get a
vote in that resolution.
