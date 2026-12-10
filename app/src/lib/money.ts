/**
 * Exact decimal arithmetic for the scanner's dollar figures.
 *
 * Every number here is integer arithmetic on `bigint`. The oracle rule — never
 * route a signed price through `f64` — is about reproducibility and does not
 * strictly apply to a figure that is only displayed. Two boundaries do.
 *
 * `number` holds integers exactly up to 2^53. A raw token balance passes that
 * at ten million units of a nine-decimal token, and a micro-dollar total passes
 * it at about $9.01bn. Both are ordinary for a token with a large supply, and
 * near the second one a double is wrong by thousands of micro-dollars. For a
 * small wallet a double would agree — integer arithmetic means nothing here has
 * to know where the line is.
 *
 * Dollars are carried as micro-dollars (1e-6), which keeps sub-cent holdings
 * visible instead of rounding them to nothing.
 */

/** Decimal digits kept in a USD figure. */
export const USD_DECIMALS = 6;

const TEN = 10n;

function pow10(n: number): bigint {
  return TEN ** BigInt(n);
}

/**
 * Split decimal text into `mantissa * 10^expo`, exactly.
 *
 * Accepts what the API's `format_price` emits (plain integer text, possibly with
 * a fractional part) and what CoinGecko emits raw (the same, sometimes with an
 * exponent suffix). Returns null rather than guessing on anything else.
 */
export function parseDecimal(text: string): { mantissa: bigint; expo: number } | null {
  const s = text.trim();
  if (!/^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(s)) return null;
  const [body, expPart] = s.split(/[eE]/);
  const exp = expPart ? Number.parseInt(expPart, 10) : 0;
  const negative = body.startsWith('-');
  const digits = body.replace(/^[+-]/, '');
  const [intPart, fracPart = ''] = digits.split('.');
  const mantissa = BigInt(`${intPart || '0'}${fracPart}`);
  return {
    mantissa: negative ? -mantissa : mantissa,
    expo: exp - fracPart.length,
  };
}

/**
 * Micro-dollars held, given a raw token amount and a decimal price string.
 *
 * Truncates toward zero, matching `pq_core::parse_decimal_price`: a figure on
 * screen is never larger than the arithmetic supports.
 */
export function usdMicros(
  amountRaw: bigint,
  decimals: number,
  priceText: string,
): bigint | null {
  const price = parseDecimal(priceText);
  if (!price) return null;
  // amount/10^decimals * mantissa*10^expo, carried at 10^-6.
  const shift = price.expo + USD_DECIMALS - decimals;
  const product = amountRaw * price.mantissa;
  return shift >= 0 ? product * pow10(shift) : product / pow10(-shift);
}

const groups = (digits: string): string =>
  digits.replace(/\B(?=(\d{3})+(?!\d))/g, ',');

/**
 * A dollar figure for display.
 *
 * Two decimal places above a cent. Below that, enough places to show the value
 * instead of rounding it to `$0.00` — dust is still exposure, and a scanner that
 * silently zeroes a long-tail holding is reporting the opposite of the truth.
 */
export function formatUsd(micros: bigint): string {
  const negative = micros < 0n;
  const abs = negative ? -micros : micros;
  const whole = abs / 1_000_000n;
  const frac = (abs % 1_000_000n).toString().padStart(USD_DECIMALS, '0');
  let body: string;
  if (abs === 0n) {
    body = '0.00';
  } else if (abs >= 10_000n) {
    // 10,000 micro-dollars is a cent.
    body = `${groups(whole.toString())}.${frac.slice(0, 2)}`;
  } else {
    // Under a cent: show two digits from the first significant one.
    const keep = Math.min(USD_DECIMALS, frac.search(/[1-9]/) + 2);
    body = `0.${frac.slice(0, keep)}`;
  }
  return `${negative ? '-' : ''}$${body}`;
}

/** A token balance for display: grouped integer part, fraction trimmed. */
export function formatAmount(amountRaw: bigint, decimals: number): string {
  if (decimals === 0) return groups(amountRaw.toString());
  const scale = pow10(decimals);
  const whole = amountRaw / scale;
  const frac = (amountRaw % scale).toString().padStart(decimals, '0');
  // Six places is more than any holding needs on screen; the exact raw amount
  // is what the arithmetic above uses, so nothing is lost by shortening here.
  const shown = frac.slice(0, 6).replace(/0+$/, '');
  return shown ? `${groups(whole.toString())}.${shown}` : groups(whole.toString());
}

// ---------------------------------------------------------------------------
// SOL and the vault's USD cap
//
// Here rather than in `vaultFlow.ts` so a page that only formats an amount does
// not pull in the transaction builder, and with it web3.js and the Buffer shim.
// ---------------------------------------------------------------------------

/** Lamports from a SOL string, exactly — `vault_cli::parse_sol` in TypeScript. */
export function parseSol(text: string): bigint {
  const trimmed = text.trim();
  if (!/^\d+(\.\d{0,9})?$/.test(trimmed)) {
    throw new Error('Enter SOL with at most 9 decimal places.');
  }
  const [whole, frac = ''] = trimmed.split('.');
  return BigInt(whole) * 1_000_000_000n + BigInt(frac.padEnd(9, '0') || '0');
}

/** USD x 1e6 from a USD string, exactly. */
export function parseUsd(text: string): bigint {
  const trimmed = text.trim();
  if (!/^\d+(\.\d{0,6})?$/.test(trimmed)) {
    throw new Error('Enter USD with at most 6 decimal places.');
  }
  const [whole, frac = ''] = trimmed.split('.');
  return BigInt(whole) * 1_000_000n + BigInt(frac.padEnd(6, '0') || '0');
}

/** Lamports as SOL, trimmed. */
export function formatSol(lamports: bigint): string {
  const whole = lamports / 1_000_000_000n;
  const frac = (lamports % 1_000_000_000n).toString().padStart(9, '0').replace(/0+$/, '');
  return frac ? `${whole}.${frac}` : whole.toString();
}

/** USD x 1e6 as dollars, always two places or more. */
export function formatUsdE6(usdE6: bigint): string {
  const whole = usdE6 / 1_000_000n;
  const frac = (usdE6 % 1_000_000n).toString().padStart(6, '0');
  const trimmed = frac.replace(/0+$/, '');
  const shown = trimmed.length <= 2 ? frac.slice(0, 2) : trimmed;
  return `$${whole.toLocaleString('en-US')}.${shown}`;
}
