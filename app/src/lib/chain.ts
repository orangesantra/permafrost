/**
 * Reading Solana accounts straight from a validator.
 *
 * Deliberately plain JSON-RPC rather than an SDK. The Oracle page needs exactly
 * one account type, and the point of reading it here is that the price on screen
 * comes from the chain and not from our own API — adding a dependency to do that
 * would not make it any truer.
 */
import { RPC_URL } from './env';
import { b58decode, hex } from './hex';

/** `programs/permafrost/src/state/feed.rs`, after Anchor's 8-byte discriminator. */
export type Feed = {
  publisherId: string;
  feedId: string;
  /** The key the *next* signature must come from. */
  currentKey: string;
  /** The position the next signature will occupy. */
  seq: bigint;
  price: bigint;
  expo: number;
  liquidityUsd: bigint;
  sourceTs: bigint;
  publishTs: bigint;
  lastUpdateSlot: bigint;
  bump: number;
};

export const FEED_ACCOUNT_LEN = 166;

async function rpc<T>(method: string, params: unknown[]): Promise<T> {
  const res = await fetch(RPC_URL, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    cache: 'no-store',
  });
  if (!res.ok) throw new Error(`RPC ${method}: ${res.status} ${res.statusText}`);
  const body = (await res.json()) as { result?: T; error?: { message: string } };
  if (body.error) throw new Error(`RPC ${method}: ${body.error.message}`);
  if (body.result === undefined) throw new Error(`RPC ${method}: no result`);
  return body.result;
}

type AccountInfo = {
  value: { data: [string, string]; owner: string; lamports: number } | null;
};

export async function getAccount(
  address: string,
): Promise<{ data: Uint8Array; owner: string; lamports: number } | null> {
  const result = await rpc<AccountInfo>('getAccountInfo', [
    address,
    { encoding: 'base64', commitment: 'confirmed' },
  ]);
  if (!result.value) return null;
  const raw = Uint8Array.from(atob(result.value.data[0]), (c) =>
    c.charCodeAt(0),
  );
  return { data: raw, owner: result.value.owner, lamports: result.value.lamports };
}

/** Decode a `Feed`. Returns null when the account does not exist. */
export async function readFeed(address: string): Promise<Feed | null> {
  const account = await getAccount(address);
  if (!account) return null;
  if (account.data.length !== FEED_ACCOUNT_LEN) {
    throw new Error(
      `${address} is ${account.data.length} bytes, not a ${FEED_ACCOUNT_LEN}-byte Feed`,
    );
  }
  const d = account.data;
  const view = new DataView(d.buffer, d.byteOffset, d.byteLength);
  let at = 8; // Anchor discriminator
  const take = (n: number) => {
    const slice = d.subarray(at, at + n);
    at += n;
    return slice;
  };
  const publisherId = hex(take(32));
  const feedId = hex(take(32));
  const currentKey = hex(take(41));
  const seq = view.getBigUint64(at, true);
  at += 8;
  const price = view.getBigInt64(at, true);
  at += 8;
  const expo = view.getInt32(at, true);
  at += 4;
  const liquidityUsd = view.getBigUint64(at, true);
  at += 8;
  const sourceTs = view.getBigInt64(at, true);
  at += 8;
  const publishTs = view.getBigInt64(at, true);
  at += 8;
  const lastUpdateSlot = view.getBigUint64(at, true);
  at += 8;
  const bump = d[at];
  return {
    publisherId,
    feedId,
    currentKey,
    seq,
    price,
    expo,
    liquidityUsd,
    sourceTs,
    publishTs,
    lastUpdateSlot,
    bump,
  };
}

export const explorerTx = (signature: string): string =>
  `https://explorer.solana.com/tx/${signature}?cluster=devnet`;

export const explorerAddress = (address: string): string =>
  `https://explorer.solana.com/address/${address}?cluster=devnet`;

export { b58decode };
