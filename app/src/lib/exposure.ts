/**
 * Turning balances and prices into the rows the scanner shows.
 *
 * This lives outside the page component so the verification script can call the
 * same function the browser calls. The oracle page taught that lesson: a check
 * that re-derives what it is checking agrees with itself and proves nothing.
 */
import type { ScanAsset } from './api';
import type { Holding } from './chain';
import { short } from './hex';
import { usdMicros } from './money';

/** `MAX_SCAN_MINTS` on the API. One request's worth. */
export const MINTS_PER_SCAN = 60;

/** SOL has no mint, so CoinGecko prices it by id. */
export const SOL_ID = 'solana';

/** Decimals of a lamport balance. */
export const SOL_DECIMALS = 9;

export type ExposureRow = {
  /** Mint address, or `solana` for the native balance. */
  key: string;
  symbol: string;
  name?: string;
  amount: bigint;
  decimals: number;
  accounts: number;
  token2022: boolean;
  native: boolean;
  /** Decimal text as the API served it, or undefined when nothing priced it. */
  price?: string;
  /**
   * `not-attempted` is its own state, distinct from `none`. A holding beyond
   * the request cap is not unpriced — nothing has asked yet, and saying "no
   * price" would claim CoinGecko answered when it was never consulted.
   */
  pricedBy: ScanAsset['priced_by'] | 'not-attempted';
  /** Value in micro-dollars, absent when the holding has no price. */
  micros?: bigint;
};

export type ExposureInput = {
  lamports: bigint;
  holdings: Holding[];
  /** What the API answered, keyed by mint or by `solana`. */
  priced: Record<string, ScanAsset>;
  /** How many holdings have been sent for pricing. */
  attempted: number;
};

/** Native balance first, then holdings in the order they were read. */
export function buildRows({
  lamports,
  holdings,
  priced,
  attempted,
}: ExposureInput): ExposureRow[] {
  const rows: ExposureRow[] = [];

  if (lamports > 0n) {
    const asset = priced[SOL_ID];
    rows.push({
      key: SOL_ID,
      symbol: 'SOL',
      name: 'Solana',
      amount: lamports,
      decimals: SOL_DECIMALS,
      accounts: 1,
      token2022: false,
      native: true,
      price: asset?.price,
      pricedBy: asset?.priced_by ?? 'not-attempted',
      micros: asset?.price
        ? (usdMicros(lamports, SOL_DECIMALS, asset.price) ?? undefined)
        : undefined,
    });
  }

  holdings.forEach((holding, at) => {
    const asset = priced[holding.mint];
    rows.push({
      key: holding.mint,
      symbol: asset?.symbol ?? short(holding.mint, 4, 4),
      name: asset?.name,
      amount: holding.amount,
      decimals: holding.decimals,
      accounts: holding.accounts,
      token2022: holding.token2022,
      native: false,
      price: asset?.price,
      pricedBy: asset ? asset.priced_by : at < attempted ? 'none' : 'not-attempted',
      micros: asset?.price
        ? (usdMicros(holding.amount, holding.decimals, asset.price) ?? undefined)
        : undefined,
    });
  });

  return rows;
}

/** Total exposure in micro-dollars. Rows with no price contribute nothing. */
export function totalMicros(rows: ExposureRow[]): bigint {
  return rows.reduce((sum, row) => sum + (row.micros ?? 0n), 0n);
}

/** How many rows carry a value. */
export function pricedCount(rows: ExposureRow[]): number {
  return rows.filter((row) => row.micros !== undefined).length;
}
