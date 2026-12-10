# Permafrost app

Next.js 15, app router. Three pages: the exposure scanner (`/`), live feeds
(`/oracle`) and the migration vault (`/vault`). **`/oracle` is wired end to
end**; the other two render their shell and say what is missing.

## Run it

```sh
cp .env.local.example .env.local      # API base, devnet RPC, program id
npm install
npm run wasm                          # build pq-wasm and copy it into public/pq/
npm run dev
```

The oracle page needs the publisher API running:

```sh
cd ../services/oracle-publisher && cargo run -- serve
```

## Where each number on screen comes from

This split is the whole design, not an implementation detail:

| On screen | Read from |
|---|---|
| price, `seq`, `current_key` | the **feed account**, over JSON-RPC from a validator |
| ML-DSA attestation, signatures, history | the **publisher API** |
| wallet token prices (`/scan`) | the publisher API, which holds the CoinGecko key |

A page that took its price from our API instead of from the chain would be
trusting our server rather than a validator. So `src/lib/chain.ts` reads and
decodes the `Feed` account itself, with plain `fetch` and no SDK — adding a
dependency to do that would not make it any truer.

## Verifying, and who checks what

`src/lib/attestation.ts` runs four checks, deliberately split by whose code does
the checking:

1. **ML-DSA-65** — `@noble/post-quantum`, an implementation independent of the
   Rust signer. Checking our own signature with our own code would prove little.
2. **Publisher identity** — `keccak256(ml_dsa_public_key)` against the
   `publisher_id` in the feed account.
3. **The signed bytes against the chain** — decode the payload and compare
   *every* field with the feed account. This is the strongest check a page can
   make: it proves the program accepted these exact bytes, not merely that a
   transaction confirmed.
4. **Winternitz** — via `pq-wasm`, because no third-party library implements the
   scheme. The key that signed an update is the one the *previous* update
   committed to, so the page reads two history records to get it.

Check 3 earned its keep during development: an earlier version compared only
`seq` and the rotated key, so a tampered **price** still matched the chain and
the page showed a green "accepted on-chain" badge beside a forged number.

```sh
npm run verify:live     # runs those same checks against live data, in node
npm run wasm:node       # needed once, for the Winternitz check in node
```

That script imports the page's own `verifyAttestation`, so a green run means the
page would show every badge passing — and that flipping one byte shows them
failing.

## Styling

Inline styles with CSS custom properties in `globals.css`, carried over from the
design canvas as-is rather than rewritten in Tailwind. The design is the spec;
matching it exactly mattered more than the utility classes.

## pq-wasm

Loaded at runtime from `public/pq/` by `src/lib/pq.ts`, not bundled — a static
`fetch` behaves the same under webpack and Turbopack, while wasm-pack's bundler
target needs setup that differs between them. Client-side only: it is signing
code and needs `crypto.getRandomValues`.
