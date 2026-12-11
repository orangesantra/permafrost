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
 *
 * Defaults to the publisher's `POST /rpc`, not to a public mainnet endpoint.
 * That is the whole point: anything `NEXT_PUBLIC_*` is compiled into this
 * bundle and served to every visitor, so a keyed RPC URL set here is a
 * published key. The publisher holds the endpoint instead, reads it from its
 * own environment, and forwards only the three methods this file calls. The
 * shared public endpoint — the obvious default — answers 403 after a handful
 * of requests, so it is not a working one.
 *
 * Setting this variable overrides the proxy and talks to the endpoint
 * directly. Only do that with a URL you are willing to publish.
 */
export const SCAN_RPC_URL = (
  process.env.NEXT_PUBLIC_SCAN_RPC_URL || `${API_BASE}/rpc`
).replace(/\/$/, '');

/**
 * Whether the scanner is going through the publisher's proxy rather than an
 * endpoint named here. The proxy can be off (503) or out of budget (429), and
 * the page explains those rather than showing a raw error.
 */
export const SCAN_RPC_IS_PROXIED = !process.env.NEXT_PUBLIC_SCAN_RPC_URL;
