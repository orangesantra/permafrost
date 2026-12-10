/**
 * Reading Solana accounts straight from a validator.
 *
 * Deliberately plain JSON-RPC rather than an SDK. The Oracle page needs exactly
 * one account type, and the point of reading it here is that the price on screen
 * comes from the chain and not from our own API — adding a dependency to do that
 * would not make it any truer.
 */
import { RPC_URL, SCAN_RPC_URL } from './env';
import { b58decode, b58encode, hex } from './hex';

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

/**
 * One JSON-RPC call against an explicit endpoint.
 *
 * The endpoint is a parameter rather than a constant because this file talks to
 * two clusters. Feeds and vaults are on devnet, where the program is deployed.
 * Wallet balances are read from mainnet, because CoinGecko prices mainnet mints
 * and a devnet balance has no price to look up — a scanner pointed at devnet
 * would report every holding as worth nothing, which is worse than reporting
 * nothing at all.
 */
async function rpc<T>(
  method: string,
  params: unknown[],
  endpoint: string = RPC_URL,
): Promise<T> {
  const res = await fetch(endpoint, {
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

/** SPL Token and Token-2022. A wallet can hold tokens under either. */
export const TOKEN_PROGRAM = 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA';
export const TOKEN_2022_PROGRAM = 'TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb';

export const LAMPORTS_PER_SOL = 1_000_000_000n;

/** One mint a wallet holds, summed over however many accounts hold it. */
export type Holding = {
  mint: string;
  /** Raw amount, in units of 10^-decimals. */
  amount: bigint;
  /** Token accounts holding this mint. More than one is normal. */
  accounts: number;
  token2022: boolean;
  decimals: number;
};

/** A 32-byte base58 address, which is all this page can do anything with. */
export function isAddress(text: string): boolean {
  try {
    return b58decode(text.trim()).length === 32;
  } catch {
    return false;
  }
}

export async function getBalance(owner: string): Promise<bigint> {
  const res = await rpc<{ value: number }>(
    'getBalance',
    [owner, { commitment: 'confirmed' }],
    SCAN_RPC_URL,
  );
  return BigInt(res.value);
}

/**
 * Mint and raw amount of every token account an address owns.
 *
 * Asks for `base64` with a 72-byte `dataSlice` rather than `jsonParsed`, which
 * is the obvious choice and the wrong one: a wallet with a few thousand token
 * accounts makes the parsed response large enough that the RPC refuses it
 * outright with *IMAX response size limit exceeded*, returning nothing at all.
 * Measured on a 2,421-account wallet: `jsonParsed` failed, the slice returned
 * every account. An SPL token account keeps its mint at offset 0 and its amount
 * at 64, and Token-2022 accounts share that layout before their extensions, so
 * 72 bytes is the whole of what this needs.
 *
 * The cost is `decimals`, which lives on the mint and not on the token account.
 * `readMintDecimals` fetches it from the chain rather than taking CoinGecko's
 * word for it — and CoinGecko has no answer at all for an unpriced mint.
 */
async function accountsUnder(
  owner: string,
  programId: string,
): Promise<Map<string, { amount: bigint; accounts: number }>> {
  const res = await rpc<{ value: { account: { data: [string, string] } }[] }>(
    'getTokenAccountsByOwner',
    [
      owner,
      { programId },
      {
        encoding: 'base64',
        dataSlice: { offset: 0, length: 72 },
        commitment: 'confirmed',
      },
    ],
    SCAN_RPC_URL,
  );
  const out = new Map<string, { amount: bigint; accounts: number }>();
  for (const entry of res.value) {
    const raw = Uint8Array.from(atob(entry.account.data[0]), (c) =>
      c.charCodeAt(0),
    );
    if (raw.length < 72) continue;
    const mint = b58encode(raw.subarray(0, 32));
    const amount = new DataView(
      raw.buffer,
      raw.byteOffset,
      raw.byteLength,
    ).getBigUint64(64, true);
    const seen = out.get(mint);
    if (seen) {
      seen.amount += amount;
      seen.accounts += 1;
    } else {
      out.set(mint, { amount, accounts: 1 });
    }
  }
  return out;
}

/** `decimals` for each mint, read from the chain. */
export async function readMintDecimals(
  mints: string[],
): Promise<Map<string, number>> {
  const out = new Map<string, number>();
  // One byte per mint: `decimals` sits at offset 44 of an SPL Mint, after the
  // 36-byte authority option and the 8-byte supply. Token-2022 mints keep the
  // same base layout, so one request covers both programs.
  const batches: string[][] = [];
  for (let i = 0; i < mints.length; i += 100) batches.push(mints.slice(i, i + 100));

  // Five at a time. A wallet with a few thousand mints needs a few dozen
  // requests — measured at 6.5 s sequentially — and firing all of them at once
  // is how a free RPC tier starts answering 429 instead.
  const read = async (batch: string[]) => {
    const res = await rpc<{ value: ({ data: [string, string] } | null)[] }>(
      'getMultipleAccounts',
      [
        batch,
        {
          encoding: 'base64',
          dataSlice: { offset: 44, length: 1 },
          commitment: 'confirmed',
        },
      ],
      SCAN_RPC_URL,
    );
    res.value.forEach((account, at) => {
      if (!account) return;
      const byte = atob(account.data[0]);
      if (byte.length === 1) out.set(batch[at], byte.charCodeAt(0));
    });
  };
  for (let i = 0; i < batches.length; i += 5) {
    await Promise.all(batches.slice(i, i + 5).map(read));
  }
  return out;
}

/**
 * Every non-zero token holding of an address.
 *
 * Ordered by token count descending. That is not value order — the browser
 * cannot know value before the API prices it — but it is deterministic, and it
 * puts single-unit holdings last, which is where a scan that has to stop
 * somewhere should stop.
 */
export async function getTokenHoldings(
  owner: string,
): Promise<{ holdings: Holding[]; unreadable: string[] }> {
  const [classic, t22] = await Promise.all([
    accountsUnder(owner, TOKEN_PROGRAM),
    accountsUnder(owner, TOKEN_2022_PROGRAM),
  ]);
  const mints = [...classic.keys(), ...t22.keys()].filter((mint) => {
    const amount =
      (classic.get(mint)?.amount ?? 0n) + (t22.get(mint)?.amount ?? 0n);
    return amount > 0n;
  });
  const decimals = await readMintDecimals(mints);

  const holdings: Holding[] = [];
  const unreadable: string[] = [];
  for (const mint of mints) {
    const places = decimals.get(mint);
    if (places === undefined) {
      // No mint account, so no way to scale the amount. Reporting the raw
      // integer as a balance would be off by orders of magnitude.
      unreadable.push(mint);
      continue;
    }
    const here = classic.get(mint);
    const there = t22.get(mint);
    holdings.push({
      mint,
      amount: (here?.amount ?? 0n) + (there?.amount ?? 0n),
      accounts: (here?.accounts ?? 0) + (there?.accounts ?? 0),
      token2022: there !== undefined,
      decimals: places,
    });
  }
  holdings.sort((a, b) => {
    const scale = (h: Holding) => Number(h.amount) / 10 ** h.decimals;
    return scale(b) - scale(a);
  });
  return { holdings, unreadable };
}

export const explorerTx = (signature: string): string =>
  `https://explorer.solana.com/tx/${signature}?cluster=devnet`;

export const explorerAddress = (address: string): string =>
  `https://explorer.solana.com/address/${address}?cluster=devnet`;

export { b58decode };
