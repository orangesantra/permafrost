# Permafrost — first-time user guide

**<https://app-sigma-two-34.vercel.app>**

A quantum-safe price oracle for Solana, and a vault that caps what the
breakable key can move. This page walks you through all three screens in about
five minutes.

> **Devnet only.** The oracle and vaults live on Solana devnet with play-money
> SOL. The cryptography libraries are unaudited. Never put real funds here.

---

## Before you start

| To see | You need |
|---|---|
| **Scanner** and **Oracle** | Nothing. Just open the link. |
| **Vault** | A Solana wallet extension (Phantom, Solflare or Backpack) **switched to Devnet**, with a little devnet SOL. |

Devnet SOL is free: open <https://faucet.solana.com>, pick **Devnet**, paste
your address. 1 SOL is plenty — a vault costs a fraction of a cent to open.

Everything is already running. Nothing depends on a laptop being awake.

---

## 1. Scanner — what is at risk *(no wallet needed)*

This is the page you land on.

1. Paste **any Solana mainnet address** into the box and press **scan wallet**.
   (No address handy? Press **use my wallet**, or **try an example wallet**, or paste a
   known whale address.)
2. You get a table of every SPL and Token-2022 holding, priced through
   CoinGecko and totalled in exact integer arithmetic. That total is what an
   attack on Ed25519 would be worth against that address today.
3. Look at the **Priced by** column:
   - *Listed market* — CoinGecko has a market for it.
   - *On-chain DEX* — priced from on-chain liquidity. **These are the long-tail
     tokens no mainstream oracle covers.**
   - *Not priced yet* — no CoinGecko price. The holding is still exposed.
4. If the wallet holds many mints, press **Price N more** to price the next
   batch.

**Why it matters:** every Solana address *is* an Ed25519 public key, published
by the first transaction you ever sent. The number on this page is the part a
quantum computer would collect.

Balances here come from **mainnet**, because that is where the prices exist.
The oracle and vaults are on **devnet**. Each page's footer says which.

---

## 2. Oracle — a signed price, checked in your browser *(no wallet needed)*

1. Click **Oracle** in the top nav.
2. Click any of the five feed cards. Three of them — **SPCX**, **ACT**,
   **STONK** — are long-tail SPL tokens that exist only because of CoinGecko's
   on-chain endpoints.
3. Verification runs **automatically** — there is no button to press. Four
   checks appear and should all be green:

   | Check | What it proves |
   |---|---|
   | ML-DSA-65 signature verified in your browser | FIPS 204 signature, checked by an independent library |
   | Publisher key matches the on-chain publisher ID | the key that signed is the one the program trusts |
   | The signed bytes are what the program accepted | the chain holds exactly this payload |
   | Winternitz signature verified locally | the same hash-based check the program ran on-chain |

4. **Now break it.** Tick **Tamper with one byte**. The payload glows red and
   ML-DSA, Winternitz and the chain comparison all fail together. Untick it to
   restore.
5. Watch **seq**. It is not a counter — it is the *key position*. The key that
   signed update N can never sign again, and **next key** is the one committed
   to for the update after this. Feeds update every ~60 seconds, so reload and
   watch it advance.

**If one check turns amber and says "superseded":** nothing is wrong. A newer
update landed while you were reading. The signatures still hold. Reload.

---

## 3. Vault — spend the same SOL two ways *(wallet required)*

Make sure your wallet is on **Devnet** first.

### Open one

1. Click **Vault**, then **Connect wallet**, then **Create a vault**.
2. Choose a **feed to price the cap** and a **daily limit in USD** (try `5`,
   so you can hit the ceiling easily). Both are hashed into the vault's
   address and **cannot be changed later**.
3. Press **Generate the recovery phrase**. **Write the 24 words down.** The
   copy in your browser is encrypted with a password and vanishes if you clear
   site data — the words are the only backup and nobody can reissue them.
4. Tick the confirmation, set a password twice, press **Open the vault**.

### Then, in this order

1. **Deposit** — send some devnet SOL in. Try 0.2.
2. **Spend with the wallet** — enter a small amount and press **Withdraw**.
   Watch **Remaining today** fall by the oracle's price of what you took. This
   is the Ed25519 hot path, capped in USD.
3. **Hit the ceiling** — ask for more than the cap. Refused, with the exact
   figure the program computed. The price must also be under 180 seconds old,
   or the program refuses that too.
4. **Spend with the recovery phrase** — unlock with your password, paste a
   destination address, enter an amount, sign. No wallet approval for the
   *authorisation*: that signature is Winternitz, hash-based, and uncapped.
5. **Lock down** — flips the vault to PQ-only. **This is one-way.** Try the
   wallet path again: `VaultLocked`. Try the phrase again: still works. The
   quantum-vulnerable path is gone and the vault still spends.

---

## If something looks wrong

| Symptom | Fix |
|---|---|
| Vault page says no wallet is installed | Install Phantom, Solflare or Backpack. A mobile in-app browser works; a plain mobile browser does not. |
| Wallet pops up but the transaction fails | Your wallet is on mainnet. Switch it to **Devnet**. |
| "Insufficient funds" | Get devnet SOL from <https://faucet.solana.com>. |
| A withdrawal is refused | That is the feature. Either you exceeded the daily USD cap, or the price is older than 180 seconds — wait for the next update (~60s). |
| Oracle shows prices but no signature checks | The publisher API is unreachable, so the page fell back to reading the feed accounts straight off devnet. Price, seq and key position still render; the signature checks need the API. |
| Scanner returns nothing for a valid address | It reads **mainnet**. A devnet-only address has no holdings there. |

---

## One honest caveat

Every Solana transaction still needs an Ed25519 **fee payer** signature. The
*authorisation* is quantum-safe; paying for the packet is not. Breaking the fee
payer's key spends that wallet's SOL and forges nothing, because the signed
message binds the amount, the destination and the next key.

More detail: `README.md`, `docs/submission.md`, `docs/threat-model.md`.
