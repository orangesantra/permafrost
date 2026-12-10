/**
 * Client for the publisher's HTTP API.
 *
 * What this API is for: the ML-DSA attestation (3,309-byte signature, 1,952-byte
 * key) cannot fit in a Solana transaction, so it lives off chain and only the
 * publisher has it. Everything the chain *can* hold is read from the chain in
 * `chain.ts`. A page that took its price from here instead would be trusting
 * this server rather than a validator, which is backwards.
 */
import { API_BASE } from './env';

export type Publisher = {
  publisher_id: string;
  mldsa_public_key: string;
};

export type FeedEntry = {
  label: string;
  slug: string;
  address: string;
  feed_id: string;
  source: 'simple_price' | 'onchain_token';
  source_key: string;
  min_liquidity_usd?: number;
  max_deviation_pct: number;
};

export type FeedsResponse = { publisher: Publisher; feeds: FeedEntry[] };

export type Attestation = {
  feed: string;
  label: string;
  seq: number;
  price: string;
  price_mantissa: number;
  expo: number;
  liquidity_usd: number;
  source_ts: number;
  publish_ts: number;
  age_secs: number;
  next_key: string;
  tx_signature: string;
  payload_hex: string;
  mldsa_public_key: string;
  mldsa_signature: string;
  wots_signature: string;
  coingecko: { endpoint: string; raw_price: string; last_updated_at?: number };
};

export type HistoryPoint = {
  seq: number;
  price: string;
  price_mantissa: number;
  expo: number;
  publish_ts: number;
  tx_signature: string;
  raw_price: string;
  payload_hex?: string;
  mldsa_signature?: string;
  wots_signature?: string;
};

export type HistoryResponse = {
  feed: string;
  label: string;
  count: number;
  points: HistoryPoint[];
};

export type FeedHealth = {
  label: string;
  feed: string;
  ok: boolean;
  seq?: number;
  publish_ts?: number;
  age_secs?: number;
};

export type HealthResponse = {
  ok: boolean;
  max_staleness_secs: number;
  feeds: FeedHealth[];
};

export type ScanAsset = {
  mint: string;
  symbol?: string;
  name?: string;
  decimals?: number;
  price?: string;
  raw_price?: string;
  priced_by: 'coingecko_simple' | 'coingecko_onchain' | 'none';
  liquidity_usd?: number;
};

export type ScanResponse = {
  assets: ScanAsset[];
  unpriced: string[];
  upstream_calls: number;
};

async function get<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, { ...init, cache: 'no-store' });
  if (!res.ok) {
    // The API puts a sentence in `error`; surfacing it beats "request failed",
    // especially for a 429 from the scanner's upstream budget.
    let detail = `${res.status} ${res.statusText}`;
    try {
      const body = (await res.json()) as { error?: string };
      if (body.error) detail = body.error;
    } catch {
      /* not JSON; keep the status line */
    }
    throw new Error(detail);
  }
  return (await res.json()) as T;
}

export const api = {
  feeds: () => get<FeedsResponse>('/feeds'),
  latest: (key: string) => get<Attestation>(`/feeds/${key}/latest`),
  history: (key: string, limit = 50, full = false) =>
    get<HistoryResponse>(
      `/feeds/${key}/history?limit=${limit}${full ? '&full=true' : ''}`,
    ),
  health: () => get<HealthResponse>('/health'),
  scan: (mints: string[], ids: string[]) => {
    const q = new URLSearchParams();
    if (mints.length) q.set('mints', mints.join(','));
    if (ids.length) q.set('ids', ids.join(','));
    return get<ScanResponse>(`/scan?${q}`);
  },
};
