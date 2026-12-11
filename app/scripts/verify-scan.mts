/**
 * Check the scanner's arithmetic and its two data sources, live.
 *
 *   cd app && npm run verify:scan
 *
 * Needs the API running, and `NEXT_PUBLIC_SCAN_RPC_URL` set to a mainnet
 * endpoint that will answer more than a handful of requests.
 *
 * Two things here are worth more than the rest. The parity check decodes the
 * same wallet twice — once the compact way the page does it, once the obvious
 * `jsonParsed` way — and demands they agree, because the compact path exists to
 * dodge a response-size limit and a silent disagreement would misreport
 * balances. And the float check asserts that `number` gets a long-tail holding
 * *wrong*, which is the only reason `lib/money.ts` is written in `bigint`.
 */
import { api } from '../src/lib/api.js';
import { formatPrice } from '../src/lib/attestation.js';
import {
  getBalance,
  getTokenHoldings,
  isAddress,
  readMintDecimals,
  TOKEN_PROGRAM,
  TOKEN_2022_PROGRAM,
} from '../src/lib/chain.js';
import { SCAN_RPC_IS_PROXIED, SCAN_RPC_URL } from '../src/lib/env.js';
import {
  buildRows,
  MINTS_PER_SCAN,
  pricedCount,
  SOL_ID,
  totalMicros,
} from '../src/lib/exposure.js';
import { formatAmount, formatUsd, parseDecimal, usdMicros } from '../src/lib/money.js';

let pass = 0;
let fail = 0;
const check = (name: string, ok: boolean, detail = '') => {
  if (ok) {
    pass++;
    console.log(`  ok   ${name}`);
  } else {
    fail++;
    console.log(`  FAIL ${name}${detail ? ` -- ${detail}` : ''}`);
  }
};

const EXAMPLE = 'EPzqisGz8Q9s1tLrgTXp8QZfdQSGwxLLFS998mr8d4v5';

console.log('arithmetic');

// Shapes the API emits (`format_price`: plain integer text) and shapes
// CoinGecko emits raw (long fractions, occasionally exponent form).
const decimal = (text: string, mantissa: bigint, expo: number) => {
  const got = parseDecimal(text);
  return got !== null && got.mantissa === mantissa && got.expo === expo;
};
check('parseDecimal: plain integer', decimal('68000', 68_000n, 0));
check('parseDecimal: fraction', decimal('138.427283', 138_427_283n, -6));
check('parseDecimal: exponent form', decimal('7.25e-6', 725n, -8));
check('parseDecimal: rejects junk', parseDecimal('1.2.3') === null);
check('parseDecimal: rejects empty', parseDecimal('') === null);

// 3,102.917104 SPCX at $138.427283 is $429,528.384080948432, computed with
// arbitrary-precision decimals outside this file so the test is not just the
// implementation restated. Truncated at micro-dollars, that is the figure below.
check(
  'usdMicros: a real holding',
  usdMicros(3_102_917_104n, 6, '138.427283') === 429_528_384_080n,
  String(usdMicros(3_102_917_104n, 6, '138.427283')),
);
// A sub-cent holding of a long-tail token still has a value, and micro-dollar
// resolution keeps it: 0.007250529 ACT at $0.0116929942263377.
check(
  'usdMicros: a sub-cent holding survives',
  usdMicros(7_250_529n, 9, '0.0116929942263377') === 84n,
  String(usdMicros(7_250_529n, 9, '0.0116929942263377')),
);
check(
  'usdMicros: one whole SOL at a round price',
  usdMicros(1_000_000_000n, 9, '59.55') === 59_550_000n,
);
check('usdMicros: a zero balance is zero', usdMicros(0n, 6, '138.42') === 0n);
check('usdMicros: an unparseable price is null', usdMicros(1n, 6, 'n/a') === null);

// Why this module is bigint, stated as the two boundaries it avoids rather than
// as a general claim about floating point. For an ordinary wallet a double
// would in fact agree; these are the magnitudes where it stops agreeing, and
// integer arithmetic is what makes it unnecessary to know where they are.
{
  // One: a raw balance. 2^53 is 9,007,199,254,740,992, which a nine-decimal
  // token passes at ten million units — unremarkable for a large supply.
  const balance = 10_000_000_000_000_001n;
  check(
    'a realistic raw balance does not survive a round trip through number',
    BigInt(Math.trunc(Number(balance))) !== balance,
  );

  // Two: the product. Micro-dollars pass 2^53 at about $9.01bn, so a total
  // that large is computed wrong — here by 12,218 micro-dollars.
  const amount = 458_744_792_229_326_724n;
  const exact = usdMicros(amount, 6, '138.427283')!;
  const viaFloat = BigInt(
    Math.trunc((Number(amount) / 1e6) * Number('138.427283') * 1e6),
  );
  check(
    'usdMicros: exact past where a double stops being exact',
    exact === 63_502_795_178_705_211_322n,
    String(exact),
  );
  check(
    'and a float product diverges there',
    viaFloat !== exact,
    `float ${viaFloat} vs exact ${exact}`,
  );
}

// Truncation, never rounding up: the convention `parse_decimal_price` follows.
check(
  'usdMicros truncates toward zero',
  usdMicros(1n, 0, '0.0000009') === 0n,
  String(usdMicros(1n, 0, '0.0000009')),
);
check('formatUsd: a cent', formatUsd(10_000n) === '$0.01');
check('formatUsd: thousands are grouped', formatUsd(429_527_443_289n) === '$429,527.44');
check('formatUsd: sub-cent does not render as zero', formatUsd(4_200n) === '$0.0042');
check('formatUsd: one micro-dollar is visible', formatUsd(1n) === '$0.000001');
check('formatUsd: zero', formatUsd(0n) === '$0.00');
check('formatAmount: scales by decimals', formatAmount(3_102_917_104n, 6) === '3,102.917104');
check('formatAmount: no decimals', formatAmount(42n, 0) === '42');
check('formatAmount: trailing zeros trimmed', formatAmount(1_500_000_000n, 9) === '1.5');

console.log('\nmainnet balances');
check('the example address parses', isAddress(EXAMPLE));
check('a truncated address does not', !isAddress(EXAMPLE.slice(0, 20)));

if (SCAN_RPC_IS_PROXIED) {
  console.log(
    `note: NEXT_PUBLIC_SCAN_RPC_URL is unset, so these reads go through the\n` +
      `      publisher's proxy at ${SCAN_RPC_URL}. A 503 means the publisher has\n` +
      `      no SCAN_RPC_URL configured; a 502 usually means it is still on the\n` +
      `      shared public endpoint, which rate-limits after a few requests.\n`,
  );
}

const lamports = await getBalance(EXAMPLE);
check('native balance read', lamports > 0n, `${lamports} lamports`);

const { holdings, unreadable } = await getTokenHoldings(EXAMPLE);
check('token holdings read', holdings.length > 0, `${holdings.length} mints`);
check('every holding is non-zero', holdings.every((h) => h.amount > 0n));
check(
  'holdings are ordered by token count',
  holdings.every(
    (h, i) =>
      i === 0 ||
      Number(holdings[i - 1].amount) / 10 ** holdings[i - 1].decimals >=
        Number(h.amount) / 10 ** h.decimals,
  ),
);
check('decimals were readable for every mint', unreadable.length === 0, unreadable.join(','));
check(
  'Token-2022 holdings are found, not just the classic program',
  holdings.some((h) => h.token2022),
);

// Parity: decode the same wallet the obvious way and demand the same answer.
// `jsonParsed` is what anyone would reach for; the page uses a 72-byte slice
// because `jsonParsed` fails outright on wallets with thousands of accounts.
{
  const naive = new Map<string, { amount: bigint; decimals: number }>();
  for (const programId of [TOKEN_PROGRAM, TOKEN_2022_PROGRAM]) {
    const res = await fetch(SCAN_RPC_URL, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: 1,
        method: 'getTokenAccountsByOwner',
        params: [EXAMPLE, { programId }, { encoding: 'jsonParsed', commitment: 'confirmed' }],
      }),
    });
    const body = (await res.json()) as {
      result: {
        value: {
          account: {
            data: {
              parsed: {
                info: {
                  mint: string;
                  tokenAmount: { amount: string; decimals: number };
                };
              };
            };
          };
        }[];
      };
    };
    for (const entry of body.result.value) {
      const info = entry.account.data.parsed.info;
      const seen = naive.get(info.mint);
      const amount = BigInt(info.tokenAmount.amount);
      naive.set(info.mint, {
        amount: (seen?.amount ?? 0n) + amount,
        decimals: info.tokenAmount.decimals,
      });
    }
  }
  const mismatches = holdings.filter((h) => {
    const other = naive.get(h.mint);
    return !other || other.amount !== h.amount || other.decimals !== h.decimals;
  });
  check(
    'the 72-byte slice decodes what jsonParsed reports',
    mismatches.length === 0,
    mismatches.map((m) => m.mint).join(','),
  );
  const nonZeroNaive = [...naive.values()].filter((v) => v.amount > 0n).length;
  check(
    'and finds the same number of non-zero mints',
    nonZeroNaive === holdings.length,
    `${nonZeroNaive} vs ${holdings.length}`,
  );
}

console.log('\npricing through the API');
const attempted = Math.min(holdings.length, MINTS_PER_SCAN);
const scanned = await api.scan(
  holdings.slice(0, attempted).map((h) => h.mint),
  [SOL_ID],
);
const byMint = new Map(scanned.assets.map((a) => [a.mint, a]));
check('the API answered for SOL', byMint.get(SOL_ID)?.price !== undefined);
check(
  'a long-tail mint was priced from on-chain pools',
  scanned.assets.some((a) => a.priced_by === 'coingecko_onchain' && a.price),
);
check(
  'an unpriced mint is listed, not dropped',
  scanned.unpriced.every((mint) => byMint.has(mint)) &&
    scanned.unpriced.every((mint) => byMint.get(mint)?.priced_by === 'none'),
);
check(
  'every priced asset carries a parseable price',
  scanned.assets.every((a) => a.price === undefined || parseDecimal(a.price) !== null),
);

// Cross-source agreement on decimals. CoinGecko reports them too; if the chain
// and CoinGecko disagree, one of them would misplace the decimal point and
// every value in the table would be out by a power of ten.
{
  const chainDecimals = await readMintDecimals(holdings.map((h) => h.mint));
  const compared = scanned.assets.filter(
    (a) => a.decimals !== undefined && chainDecimals.has(a.mint),
  );
  const disagree = compared.filter((a) => chainDecimals.get(a.mint) !== a.decimals);
  check(
    `chain decimals agree with CoinGecko on all ${compared.length} mints it knows`,
    compared.length > 0 && disagree.length === 0,
    disagree.map((a) => `${a.mint}: chain ${chainDecimals.get(a.mint)} vs cg ${a.decimals}`).join(', '),
  );
}

// The rows the page renders, built by the function the page calls. Not a
// second implementation of it: a check that re-derives its subject agrees with
// itself whatever either one does.
{
  const priced = Object.fromEntries(scanned.assets.map((a) => [a.mint, a]));
  const rows = buildRows({ lamports, holdings, priced, attempted });

  check(
    'every holding appears as a row, native balance included',
    rows.length === holdings.length + (lamports > 0n ? 1 : 0),
    `${rows.length} rows for ${holdings.length} holdings`,
  );
  check('the native balance leads the table', rows[0]?.key === SOL_ID);
  check(
    'a row with no price carries no value',
    rows.every((row) => row.price !== undefined || row.micros === undefined),
  );
  check(
    'a row the API was never asked about says so',
    rows
      .slice(lamports > 0n ? 1 : 0)
      .every((row, at) => (at < attempted) === (row.pricedBy !== 'not-attempted')),
  );
  check('the wallet totals above zero', totalMicros(rows) > 0n, formatUsd(totalMicros(rows)));

  // If the API answers with nothing, the table must say nothing — not carry a
  // figure over from somewhere else. A scanner that invents a total when
  // pricing fails is worse than one that fails visibly.
  {
    const empty = buildRows({ lamports, holdings, priced: {}, attempted });
    check('with no prices at all, the total is zero', totalMicros(empty) === 0n);
    check(
      'and every row admits it has no price',
      empty.every((row) => row.micros === undefined && row.price === undefined),
    );
    check('while still listing every holding', empty.length === rows.length);
  }

  // And the total has to depend on the price that was served. Halving a decimal
  // is exact — multiply the mantissa by five and drop the exponent one place —
  // so the halved total must match to within the micro-dollar each row
  // truncates on its own.
  {
    const half = (text: string): string => {
      const parsed = parseDecimal(text);
      if (!parsed) throw new Error(`unhalvable price ${text}`);
      return formatPrice(parsed.mantissa * 5n, parsed.expo - 1);
    };
    const halved = Object.fromEntries(
      Object.entries(priced).map(([mint, asset]) => [
        mint,
        { ...asset, price: asset.price === undefined ? undefined : half(asset.price) },
      ]),
    );
    const cheap = totalMicros(buildRows({ lamports, holdings, priced: halved, attempted }));
    const full = totalMicros(rows);
    const drift = full / 2n - cheap;
    check(
      'halving every price halves the total',
      drift >= 0n && drift <= BigInt(rows.length),
      `${formatUsd(full)} -> ${formatUsd(cheap)} (drift ${drift} micro-dollars)`,
    );
  }
  check('more than one holding contributed', pricedCount(rows) > 1);

  // An unpriced holding must not quietly vanish from the table; it is still a
  // balance behind the same key.
  const unpricedRows = rows.filter((row) => row.pricedBy === 'none');
  check(
    'unpriced holdings are still rows',
    unpricedRows.length === scanned.unpriced.length,
    `${unpricedRows.length} rows vs ${scanned.unpriced.length} reported`,
  );

  console.log(
    `\n  ${formatUsd(totalMicros(rows))} exposed across ${pricedCount(rows)} priced holdings, ${rows.length} rows`,
  );
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
