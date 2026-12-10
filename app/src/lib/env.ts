/** Configuration, read once so a missing value fails loudly and in one place. */
function required(name: string, value: string | undefined): string {
  if (!value) {
    throw new Error(
      `${name} is not set. Copy app/.env.local.example to app/.env.local.`,
    );
  }
  return value.replace(/\/$/, '');
}

export const API_BASE = required(
  'NEXT_PUBLIC_API_BASE',
  process.env.NEXT_PUBLIC_API_BASE,
);
export const RPC_URL = required(
  'NEXT_PUBLIC_RPC_URL',
  process.env.NEXT_PUBLIC_RPC_URL,
);
export const PROGRAM_ID = required(
  'NEXT_PUBLIC_PROGRAM_ID',
  process.env.NEXT_PUBLIC_PROGRAM_ID,
);

/**
 * Where the scanner reads wallet balances — mainnet, for the reason given in
 * `chain.ts`. Unlike the three above this one is optional: the oracle and vault
 * pages do not need it, and a missing value should not take them down.
 */
export const SCAN_RPC_URL = (
  process.env.NEXT_PUBLIC_SCAN_RPC_URL || 'https://api.mainnet-beta.solana.com'
).replace(/\/$/, '');

/**
 * Whether the scanner is falling back to the shared public endpoint. It rejects
 * with a bare `403 Access forbidden` after a handful of requests, so the page
 * explains that rather than showing the raw error.
 */
export const SCAN_RPC_IS_PUBLIC = !process.env.NEXT_PUBLIC_SCAN_RPC_URL;
