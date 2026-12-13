# Three-minute demo video

For the Long Tail CoinGecko hackathon submission. Written to be read aloud over
a screen recording. ~405 words, which is 2:48 at a natural 145 wpm — the slack
is deliberate, because reading to the second makes you sound rushed.

Every number here is in `docs/measurements.md`. Do not round them up on camera.

---

## Before you hit record

**Pre-flight** — run this and confirm all green:

```sh
curl -s https://p01--permafrost--ms2nzmqvrltd.code.run/health | grep -q '"ok":true' \
  && echo "feeds fresh" || echo "STOP: feeds stale"
```

**Have open, in this tab order:**

1. `https://app-sigma-two-34.vercel.app/` — scanner, wallet already pasted but **not** submitted (the button is **scan wallet**)
2. `https://app-sigma-two-34.vercel.app/oracle`
3. `https://app-sigma-two-34.vercel.app/vault`
4. Solana Explorer on the program, devnet

**A wallet with interesting holdings** for the scanner. Any active mainnet
wallet works; one with 50+ token accounts makes the total land harder.

### Do not film

- `.env`, `keys/`, or any terminal that has `cat .env` in its scrollback
- Your shell history (`Ctrl-R` on camera has ended worse demos than this one)
- Browser devtools Network tab — not because it leaks (the RPC proxy exists so
  it cannot), but because it invites a question you do not have 10 seconds for

Clear the terminal scrollback before recording if a terminal is in frame.

---

## The recorded voiceover is one revision behind

`video-assets/narration.wav` was generated before two numbers were corrected,
and still says *"twenty-nine significant digits"* and *"37,816"*. The text
files here are right; the audio is not, and the toolchain that produced it is
no longer on this machine.

Reading it yourself is the simplest fix, and `video-assets/captions.srt` is
timed to that old audio, so it will need re-timing to your own read either way.

---

## The script

### Beat 1 — the problem (0:00–0:22)

> *Screen: scanner, wallet pasted in the box but **not** submitted.*
>
> The hero now cycles three taglines on an ~11-second loop, typing and
> backspacing. Let one finish before you speak, or you open the video talking
> over a backspace. The one to open on is **"Quantum computers break one of
> your keys. Not both."** — it is the whole project in six words. Press
> **scan wallet** as you reach "Shor's algorithm breaks Ed25519".

This is a Solana wallet. Every address on Solana **is** an Ed25519 public key —
not a hash of one, the key itself. So the moment a wallet transacts, its public
key is on chain forever. Shor's algorithm breaks Ed25519. This tool prices
exactly what that would cost you.

### Beat 2 — the scanner (0:22–0:50)

> *Screen: the exposure total counts up as the scan lands — do not scroll
> until it stops.*
>
> Then the three stat cards and the value-split bar. Pause on **long tail**:
> it counts the holdings only CoinGecko's on-chain endpoint can price, which
> is the entire argument for this project existing.

Every SPL and Token-2022 holding, priced through CoinGecko, totalled in exact
integer arithmetic. The prices come back as decimal strings, and CoinGecko's on-chain endpoint
returns up to forty-five significant digits. A double holds fifteen. We never parse a signed
price into an `f64`, because the digits a double drops would be *inside* the
signature. And every CoinGecko call here runs server-side, so no API key ever
reaches the browser.

### Beat 3 — the oracle (0:50–1:45)

> *Screen: /oracle. Let a `seq` tick over on camera if you can — it is the most
> convincing two seconds in the video.*

Five live devnet feeds. Three of them — SPCX, ACT, STONK — are long-tail SPL
tokens no mainstream oracle covers. CoinGecko's on-chain endpoint is the only
way to price them, and each carries a liquidity floor: below it the publisher
skips the feed rather than sign a thin price.

Here is the unusual part. Each price carries a **Winternitz one-time
signature**, and the Solana program verifies it **on-chain** — the whole price
update costs 37,818 compute units, under three percent of a transaction's
budget.

Winternitz keys are one-time, and there is no local counter: the on-chain
`seq` **is** the key position. Two publishers cannot drift into signing twice
at one position. The same payload also carries an ML-DSA-65 signature, for
consumers that cannot run the on-chain check.

### Beat 4 — the vault (1:45–2:30)

> *Screen: /vault. The daily-limit bar fills on load.*
>
> Do a small withdrawal and let **Remaining today** fall by the oracle's price
> of what you took. Then ask for more than the cap and hold on the refusal
> long enough to read the figure the program computed.
>
> Save **lock down** for the final line of this beat. The vault card ices over
> as it completes — that is the best two seconds in the video, and it only
> happens once per vault, so do not waste it on a rehearsal.

Those prices then do a job. This vault has two keys.

The Ed25519 hot key — the quantum-vulnerable one — spends freely up to a
dollar-per-day ceiling, priced by this oracle at the moment of withdrawal, and
refused outright if the feed is more than 180 seconds old. Watch it refuse.

The second key is hash-based, derived from a 24-word phrase. It is uncapped,
and it can lock the vault to post-quantum-only. That is one-way: after
lockdown the breakable path is dead, and the hash-based one still works.

### Beat 5 — close (2:30–3:00)

> *Screen: explorer on the program, then the live URL.*

It is live on devnet now — program deployed, IDL published on-chain, five feeds
signing every minute from a hosted publisher that does not depend on my laptop.
Four CoinGecko endpoints, each chosen for a different reason.

Every number I quoted is measured and reproducible, and the repo says how each
one was taken.

Permafrost: a quantum-safe path from a CoinGecko price to custody — for the
assets nobody else prices.

---

## If you run long

Cut from Beat 2, not Beat 3. The scanner is the easiest beat to shorten and the
oracle is the one being judged. The two sentences to drop first are the `f64`
aside and the server-side API key note — both are in the README.

## If you run short

Add one sentence to Beat 4: *"Both refusals are exercised end to end on devnet,
with transaction signatures in the repo."* Verifiability is the thing this
project has more of than its competitors, and it is worth spending spare
seconds on.
