# CoinGecko API notes

Real responses captured 2026-12-09 with the project's Analyst key. Field names
and value *shapes* here are verified, not inferred from documentation.

## Plan and quota

`GET /key` reported:

| | |
|---|---|
| Rate limit | **500 requests/minute** |
| Monthly credits | **500,000** |

The publisher's budget from `plan.md` §7.4 (5 feeds × 1/min, plus liquidity
checks every 10 min) is roughly **230,000 calls/month** — comfortable, but about
half the allowance. Raise `PUBLISH_INTERVAL_SECS` if feeds are added.

## Gotcha 1: the key is Pro, so the root URL matters

A Pro/Analyst key against `api.coingecko.com` fails with a *400*, not a 401:

```json
{"error_code":10010,"status":{"error_message":
 "If you are using Pro API key, please change your root URL from
  api.coingecko.com to pro-api.coingecko.com"}}
```

Correct pairing:

| Plan | Base URL | Header |
|---|---|---|
| Analyst / Pro | `https://pro-api.coingecko.com/api/v3` | `x-cg-pro-api-key` |
| Demo (free) | `https://api.coingecko.com/api/v3` | `x-cg-demo-api-key` |

## Gotcha 2: on-chain prices are 40+ digit decimal strings

`GET /onchain/simple/networks/solana/token_price/{mint1,mint2,mint3}` — several
mints in **one** call, comma separated:

```json
{"data":{"type":"simple_token_price","attributes":{"token_prices":{
  "6GmAFSYs4gk3FDao5FzzySQpPZaWsa4rUJHacpMpUNgx":
    "0.057459429732182516504071119133093961457838911",
  "GJAFwWjJ3vnTsrQVabjBVK2TYB1YtRCQXRDfDgUnpump":
    "0.0116929942263377301048333188405232758823670352",
  "SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb":
    "132.21847398322933838159397185020929401509874"
}}}}
```

**45 significant digits.** `f64` carries ~15–17, so parsing through a float
would silently alter the value that gets signed. Always use
`pq_core::parse_decimal_price`, which is tested against these exact strings
(`u2_real_coingecko_onchain_strings`) and truncates — never rounds up — to 9
significant digits:

| Input | `(mantissa, expo)` |
|---|---|
| `132.218473983229338...` | `(132218473, -6)` |
| `0.057459429732182516...` | `(574594297, -10)` |
| `0.011692994226337730...` | `(116929942, -10)` |

## Gotcha 3: the liquidity field differs between endpoints

`GET /onchain/networks/solana/tokens/{mint}`:

```
name                  SpaceX - Backpack Securities
symbol                SPCX
address               SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb
decimals              6
total_reserve_in_usd  4345952.836369209086558308
volume_usd            {"h24": "11889680.8853589"}
price_usd             132.2184739832
fdv_usd               14066746.0023575
market_cap_usd        14067010.4580805
```

- Liquidity on the **token** endpoint is `total_reserve_in_usd`.
- Liquidity on a **pool** object is `reserve_in_usd`. Different field; easy to
  confuse when writing the `min_liquidity_usd` check.
- `price_usd` here is *less* precise (12 digits) than the `token_price`
  endpoint. Use `token_price` for anything that gets signed.
- `decimals` is needed by the scanner to convert raw token amounts to UI units.

## Gotcha 4: pool relationships prefix the network

`GET /onchain/networks/solana/trending_pools` returns base tokens as
`solana_<mint>`, e.g. `solana_SPCXxcq...`. Split on the first `_` to recover the
mint.

## Simple price (for SOL/BTC feeds)

`GET /simple/price?ids=solana,bitcoin&vs_currencies=usd&include_last_updated_at=true`

```json
{"solana":{"usd":60.07,"last_updated_at":1796804288},
 "bitcoin":{"usd":48072,"last_updated_at":1796804298}}
```

Note: here `usd` is a JSON **number**, not a string. Serialise it back to a
decimal string before parsing, or read it with a decimal-preserving JSON reader
— do not let it land in an `f64` on the way to a signature.
`last_updated_at` is the `source_ts` for the signed message.

## Candidate long-tail feeds

From `trending_pools`, mints with liquidity above the §7.1 floor of $250k:

| Symbol | Liquidity USD | Mint |
|---|---:|---|
| SPCX | 4,345,953 | `SPCXxcqXj6e5dJDVNovHN8744zkbhM2bYudU45BimGb` |
| CATE | 1,301,080 | `Ai66LHZG9MCzg1WKdawwqduVAXpNDUuV8M3uyq5ppump` |
| ACT | 1,212,413 | `GJAFwWjJ3vnTsrQVabjBVK2TYB1YtRCQXRDfDgUnpump` |
| STONK | 962,255 | `6GmAFSYs4gk3FDao5FzzySQpPZaWsa4rUJHacpMpUNgx` |

**Caveat before committing to these.** They came from *trending* pools, which
skews heavily toward memecoins. That is on-theme for a long-tail oracle, but a
trending token can lose most of its liquidity within days — and the demo is on
Dec 14. SPCX is the safest of the four (a tokenised-equity product with ~$4.3M
reserve and ~$11.9M daily volume rather than a meme). Re-check liquidity on
Dec 13 and keep the feed list in `feeds.toml` so swapping a mint needs no code
change.
