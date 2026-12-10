# Permafrost app

Next.js 15, app router. Three pages: the exposure scanner (`/`), live feeds
(`/oracle`) and the migration vault (`/vault`). **The scanner and the oracle are
wired end to end**; `/vault` renders its shell and says what is missing.

## Run it

```sh
cp .env.local.example .env.local      # API base, devnet RPC, program id
npm install
npm run wasm                          # build pq-wasm and copy it into public/pq/
npm run dev
```

Both wired pages need the publisher API running. It reads `feeds.toml` by a path
relative to the repo root, so start it from there:

```sh
cargo run --manifest-path services/oracle-publisher/Cargo.toml -- serve
```

For the scanner, set `NEXT_PUBLIC_SCAN_RPC_URL` to a **mainnet** endpoint. The
default is the shared public one, which answers a few requests and then returns
`403`; the page says so rather than showing the bare error.

## Where each number on screen comes from

This split is the whole design, not an implementation detail:

| On screen | Read from |
|---|---|
| price, `seq`, `current_key` | the **feed account**, over JSON-RPC from a validator |
| ML-DSA attestation, signatures, history | the **publisher API** |
| wallet token prices (`/scan`) | the publisher API, which holds the CoinGecko key |
| wallet balances, mint decimals | a **mainnet** validator, over JSON-RPC |

Two clusters, deliberately. The program is on devnet; CoinGecko prices mainnet
mints. A scanner pointed at devnet would price every holding at nothing, which
is worse than reporting nothing at all — so balances come from mainnet and the
footer says which number came from where.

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
npm run verify:scan     # the scanner's arithmetic and both of its data sources
```

Those scripts import the page's own `verifyAttestation` and `buildRows`, so a
green run means the page would show the same thing — and that flipping one byte,
or serving no prices, shows it failing. Neither re-implements what it checks: a
check that re-derives its subject agrees with itself whatever either one does.

`verify:scan` has two tests worth more than the rest. One decodes the same
wallet twice — the compact way the page does it and the obvious `jsonParsed`
way — and demands they agree. The other asserts that building rows from an
**empty** price map totals `$0.00` with every row marked unpriced, because a
scanner that invents a number when pricing fails is worse than one that fails
visibly.

## Reading balances

`getTokenAccountsByOwner` with `jsonParsed` is the obvious call and the wrong
one: on a wallet with a few thousand token accounts the parsed response is large
enough that the RPC refuses it outright with *IMAX response size limit
exceeded*, returning nothing at all. Measured on a 2,421-account wallet,
`jsonParsed` failed and a 72-byte `dataSlice` returned every account — mint at
offset 0, amount at 64, a layout Token-2022 shares before its extensions.

The cost is `decimals`, which lives on the mint. `readMintDecimals` reads it
from the chain (offset 44 of an SPL Mint) rather than taking CoinGecko's word
for it, and CoinGecko has no answer at all for an unpriced mint. `verify:scan`
asserts the two agree wherever both know: a disagreement would move every value
in the table by a power of ten.

A 2,620-mint wallet resolves in about 4 s. The table prices 60 mints per request
because that is the API's cap, ordered by token count — not by value, which the
browser cannot know until something prices it. The page says that, and offers to
price the next 60 on a click, since each one spends the shared upstream budget.

## Money

`src/lib/money.ts` is integer-only. `number` holds integers exactly to 2^53,
which a raw balance passes at ten million units of a nine-decimal token and a
micro-dollar total passes at about $9.01bn. For a small wallet a double would
agree; integer arithmetic means nothing here has to know where the line is.
Dollars are carried as micro-dollars so a sub-cent holding shows as `$0.000084`
rather than rounding to nothing.

## Styling

Inline styles with CSS custom properties in `globals.css`, carried over from the
design canvas as-is rather than rewritten in Tailwind. The design is the spec;
matching it exactly mattered more than the utility classes.

## pq-wasm

Loaded at runtime from `public/pq/` by `src/lib/pq.ts`, not bundled — a static
`fetch` behaves the same under webpack and Turbopack, while wasm-pack's bundler
target needs setup that differs between them. Client-side only: it is signing
code and needs `crypto.getRandomValues`.
