# Permafrost app

Next.js 15, app router. Three pages, all wired end to end: the exposure scanner
(`/`), live feeds (`/oracle`) and the migration vault (`/vault`).

## Run it

`../scripts/demo.sh` does all of the below, from the repo root, and waits for
the oracle to be fresh before telling you it is ready. By hand:

```sh
cp .env.local.example .env.local      # API base, devnet RPC, program id
npm install
npm run wasm                          # build pq-wasm and copy it into public/pq/
npm run dev
```

Every page needs the publisher API running, and `/oracle` needs the signing loop
too or the feeds go stale within three minutes. Both read `feeds.toml` by a path
relative to the repo root, so start them from there:

```sh
cargo run --manifest-path services/oracle-publisher/Cargo.toml -- serve
cargo run --manifest-path services/oracle-publisher/Cargo.toml -- run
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
npm run wasm:node       # needed once by the two scripts that sign or verify
npm run verify:live     # the oracle page's checks, against live data
npm run verify:scan     # the scanner's arithmetic and both of its data sources
VERIFY_FEE_PAYER=<funded devnet address> npm run verify:vault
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

## The vault

Five instructions, built in `src/lib/program.ts` and driven by
`src/lib/vaultFlow.ts` — a port of `services/oracle-publisher/src/{program,
chain}.rs`, which is the reference client and has been exercised on devnet.

`npm run verify:vault` calls the functions the page calls and **simulates** each
one against the program on devnet. Simulation executes the real program against
real account state and returns its logs, so a wrong discriminator, a wrong
account order or a wrong signed message fails there. It also does not commit —
which is the only way to test a one-time signature more than once.

Three results from it are worth stating:

- The page's `withdraw_pq` is **1,190 bytes** and its `lockdown` **1,149**: the
  same figures `docs/measurements.md` recorded from real devnet transactions
  sent by the Rust client. Two independent clients, byte-identical wire format.
- The program **accepts** a browser-signed PQ withdrawal, at 38,552 CU.
- Each refusal is asserted by its own error code, not merely as "an error". An
  empty vault refuses every withdrawal with `MathOverflow`, so a negative test
  that accepted any error would pass with signature verification removed
  entirely. Raising the amount or redirecting the destination after signing must
  fail with `InvalidSignature` (6001); signing at the wrong key position must
  fail with `InvalidSeq` (6000).

`signPqAction` refuses to sign at all when the key the phrase derives for the
vault's position is not the key the vault holds. A Winternitz key signs once:
signing anyway would spend a position the chain rejects and publish the real key
for it. That guard is the one in `plan.md` as T6, and the script checks it with
a phrase that controls nothing.

### The recovery phrase in the browser

24 BIP-39 words, generated in `pq-wasm` and never sent anywhere. The browser
keeps a copy encrypted with AES-GCM under a PBKDF2-SHA256 key (600,000 rounds,
OWASP's floor) so that `localStorage` alone is not the vault, and the plaintext
seed exists only in a variable while a signature is produced. A wrong password
fails AES-GCM's authentication tag rather than deriving different bytes, so no
typo silently signs at the wrong position.

That copy is **not** a backup: clearing site data takes it with it, which is why
the create flow will not proceed until the words have been shown and confirmed —
and why there is a **Recover with 24 words** path, without which "the words are
your backup" would be a claim the product could not honour.

Recovery needs the policy as well as the words, because the feed, the cap and
the hot owner are hashed into the address. Getting one wrong derives an address
where nothing exists, which fails clearly; it cannot land on someone else's
vault, because the first key is in that hash too. `verify:vault` asserts that.
WebCrypto's PBKDF2 offers only the SHA family, which is the second narrow
exception to this project's Keccak rule, after BIP-39's own checksum.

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

## @solana/web3.js

Pinned at `1.98.4`, imported lazily inside the functions that need it, and used
for two things only: the PDA bump search, which needs an off-curve test, and
legacy message serialisation. Reads stay on the plain JSON-RPC in `chain.ts`,
and nothing constructs a `Connection` — so the websocket and JSON-RPC stack that
carries its `npm audit` advisories (`jayson`, `stream-json`, `uuid`) is never
reached. It is also why `/vault`'s first load is 128 kB rather than 230.

## pq-wasm

Loaded at runtime from `public/pq/` by `src/lib/pq.ts`, not bundled — a static
`fetch` behaves the same under webpack and Turbopack, while wasm-pack's bundler
target needs setup that differs between them. Client-side only: it is signing
code and needs `crypto.getRandomValues`.
