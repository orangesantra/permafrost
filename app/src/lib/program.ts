/**
 * Building Permafrost instructions in the browser.
 *
 * A port of `services/oracle-publisher/src/{program,chain}.rs`, which is the
 * reference client and has been exercised on devnet. Discriminators and lengths
 * are the ones in `target/idl/permafrost.json`; `scripts/verify-vault.mts`
 * checks every address and every instruction against the program itself by
 * simulating them, so a drift here fails there rather than at a demo.
 *
 * `@solana/web3.js` is imported lazily, inside the functions that need it. It
 * is only used for what is genuinely easy to get subtly wrong — the PDA bump
 * search, which needs an off-curve test, and legacy message serialisation.
 * Reads stay on the plain JSON-RPC in `chain.ts`; nothing here constructs a
 * `Connection`, so web3.js's websocket and JSON-RPC stack is never reached.
 */
import { Buffer } from 'buffer';

import type {
  Transaction as TransactionType,
  TransactionInstruction,
} from '@solana/web3.js';

import { PROGRAM_ID, RPC_URL } from './env';
import { b58encode, hex, unhex } from './hex';

export const SYSTEM_PROGRAM = '11111111111111111111111111111111';
export const COMPUTE_BUDGET_PROGRAM = 'ComputeBudget111111111111111111111111111111';

/** The 1,232-byte packet limit, asserted before anything is sent. */
export const MAX_TX_BYTES = 1232;

/** Matches `chain.rs`: measured at 34,319 CU, far below the 200,000 default. */
export const COMPUTE_UNIT_LIMIT = 60_000;

export const WOTS_KEY_LEN = 41;
export const WOTS_SIG_LEN = 849;
export const VAULT_ACCOUNT_LEN = 8 + WOTS_KEY_LEN + 8 + 1 + 32 + 32 + 8 + 8 + 8 + 1;

/** `sha256("global:<name>")[..8]`, as Anchor computes it. From the IDL. */
const DISCRIMINATOR = {
  openVault: 'b5f8e44306af25a7',
  deposit: 'f223c68952e1f2b6',
  withdrawPq: '2eabffc46fe78319',
  withdrawEd25519: 'f891865d681c3e95',
  lockdown: '15426623e9bc8b09',
  vaultAccount: 'd308e82b02987577',
} as const;

export type VaultMode = 'Hybrid' | 'PqOnly';

/** `programs/permafrost/src/state/vault.rs`, after the 8-byte discriminator. */
export type Vault = {
  /** Verifying key for position `seq`. The next signature must come from it. */
  currentKey: string;
  seq: bigint;
  mode: VaultMode;
  ownerEd25519: string;
  feed: string;
  dailyLimitUsdE6: bigint;
  windowDay: bigint;
  spentUsdE6: bigint;
  bump: number;
};

/** An append-only writer, so a layout is spelled out exactly once. */
class Writer {
  private readonly bytes: number[] = [];

  put(data: Uint8Array | number[]): this {
    for (const byte of data) this.bytes.push(byte);
    return this;
  }

  u8(value: number): this {
    this.bytes.push(value & 0xff);
    return this;
  }

  u32(value: number): this {
    const buf = new DataView(new ArrayBuffer(4));
    buf.setUint32(0, value, true);
    return this.put(new Uint8Array(buf.buffer));
  }

  u64(value: bigint): this {
    const buf = new DataView(new ArrayBuffer(8));
    buf.setBigUint64(0, value, true);
    return this.put(new Uint8Array(buf.buffer));
  }

  hex(text: string, expectedLength: number): this {
    const bytes = unhex(text);
    if (bytes.length !== expectedLength) {
      throw new Error(`expected ${expectedLength} bytes, got ${bytes.length}`);
    }
    return this.put(bytes);
  }

  finish(expectedLength?: number): Uint8Array {
    if (expectedLength !== undefined && this.bytes.length !== expectedLength) {
      throw new Error(
        `instruction data is ${this.bytes.length} bytes, expected ${expectedLength}`,
      );
    }
    return Uint8Array.from(this.bytes);
  }
}

const discriminator = (name: keyof typeof DISCRIMINATOR) =>
  unhex(DISCRIMINATOR[name]);

export const encodeOpenVault = (
  key0Hex: string,
  ownerBase58Bytes: Uint8Array,
  dailyLimitUsdE6: bigint,
): Uint8Array =>
  new Writer()
    .put(discriminator('openVault'))
    .hex(key0Hex, WOTS_KEY_LEN)
    .put(ownerBase58Bytes)
    .u64(dailyLimitUsdE6)
    .finish(8 + WOTS_KEY_LEN + 32 + 8);

export const encodeDeposit = (lamports: bigint): Uint8Array =>
  new Writer().put(discriminator('deposit')).u64(lamports).finish(16);

export const encodeWithdrawPq = (
  seq: bigint,
  lamports: bigint,
  nextKeyHex: string,
  signatureHex: string,
): Uint8Array =>
  new Writer()
    .put(discriminator('withdrawPq'))
    .u64(seq)
    .u64(lamports)
    .hex(nextKeyHex, WOTS_KEY_LEN)
    .hex(signatureHex, WOTS_SIG_LEN)
    .finish(8 + 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN);

export const encodeWithdrawEd25519 = (lamports: bigint): Uint8Array =>
  new Writer().put(discriminator('withdrawEd25519')).u64(lamports).finish(16);

export const encodeLockdown = (
  seq: bigint,
  nextKeyHex: string,
  signatureHex: string,
): Uint8Array =>
  new Writer()
    .put(discriminator('lockdown'))
    .u64(seq)
    .hex(nextKeyHex, WOTS_KEY_LEN)
    .hex(signatureHex, WOTS_SIG_LEN)
    .finish(8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN);

/** `SetComputeUnitLimit`, instruction 2 of the ComputeBudget program. */
export const encodeComputeUnitLimit = (units: number): Uint8Array =>
  new Writer().u8(0x02).u32(units).finish(5);

/**
 * The vault's address, from the seed hash `pq-wasm` computed.
 *
 * Every policy field is inside that hash — the first key, the hot owner, the
 * feed and the allowance — so nobody can occupy this address with a feed they
 * control or a different cap. They can only create a different vault.
 *
 * The hash is a parameter rather than computed here because it must come from
 * `pq_core`, through wasm, and the loader differs between the browser and node.
 * Re-implementing it in TypeScript would be a second definition of a seed the
 * program derives — exactly what `pq-core` exists to prevent.
 */
export async function vaultAddressFromSeedHash(
  seedHashHex: string,
): Promise<{ address: string; bump: number }> {
  const { PublicKey } = await import('@solana/web3.js');
  const [address, bump] = PublicKey.findProgramAddressSync(
    [new TextEncoder().encode(VAULT_SEED_PREFIX), unhex(seedHashHex)],
    new PublicKey(PROGRAM_ID),
  );
  return { address: address.toBase58(), bump };
}

/** Matches `programs/permafrost/src/constants.rs` and `vault_seed_prefix()`. */
export const VAULT_SEED_PREFIX = 'vault';

/** The 32 bytes of an address, as hex, for the wasm signing calls. */
export async function addressToHex(base58: string): Promise<string> {
  const { PublicKey } = await import('@solana/web3.js');
  return hex(new PublicKey(base58).toBytes());
}

/** Decode a `Vault` account. Throws rather than guessing on a wrong account. */
export function decodeVault(data: Uint8Array): Vault {
  if (data.length !== VAULT_ACCOUNT_LEN) {
    throw new Error(
      `${data.length} bytes is not a ${VAULT_ACCOUNT_LEN}-byte Vault account`,
    );
  }
  const expected = discriminator('vaultAccount');
  if (!expected.every((byte, at) => data[at] === byte)) {
    // Reading some other account as a Vault would produce a plausible `seq`
    // and sign at the wrong key position, which burns a one-time key.
    throw new Error('account discriminator is not Vault: wrong address');
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const hexOf = (at: number, length: number) =>
    Array.from(data.subarray(at, at + length), (b) =>
      b.toString(16).padStart(2, '0'),
    ).join('');

  let at = 8;
  const currentKey = hexOf(at, WOTS_KEY_LEN);
  at += WOTS_KEY_LEN;
  const seq = view.getBigUint64(at, true);
  at += 8;
  const modeByte = data[at];
  at += 1;
  if (modeByte !== 0 && modeByte !== 1) {
    throw new Error(`vault mode ${modeByte} is unknown; this client is older than the program`);
  }
  const mode: VaultMode = modeByte === 0 ? 'Hybrid' : 'PqOnly';
  const ownerBytes = data.subarray(at, at + 32);
  at += 32;
  const feedBytes = data.subarray(at, at + 32);
  at += 32;
  const dailyLimitUsdE6 = view.getBigUint64(at, true);
  at += 8;
  const windowDay = view.getBigInt64(at, true);
  at += 8;
  const spentUsdE6 = view.getBigUint64(at, true);
  at += 8;
  const bump = data[at];

  return {
    currentKey,
    seq,
    mode,
    ownerEd25519: b58encode(ownerBytes),
    feed: b58encode(feedBytes),
    dailyLimitUsdE6,
    windowDay,
    spentUsdE6,
    bump,
  };
}

/** Remaining allowance for `now`, mirroring `Vault::remaining_usd_e6`. */
export function remainingUsdE6(vault: Vault, nowSeconds: number): bigint {
  const day = BigInt(Math.floor(nowSeconds / 86_400));
  if (day !== vault.windowDay) return vault.dailyLimitUsdE6;
  const left = vault.dailyLimitUsdE6 - vault.spentUsdE6;
  return left > 0n ? left : 0n;
}

/** Whether the Ed25519 path is usable at all. */
export const hotKeyEnabled = (vault: Vault): boolean =>
  vault.mode === 'Hybrid' && vault.ownerEd25519 !== SYSTEM_PROGRAM;

export type AccountSpec = {
  address: string;
  signer: boolean;
  writable: boolean;
};

/** One instruction, in the shape web3.js wants. */
export async function instruction(
  programId: string,
  accounts: AccountSpec[],
  data: Uint8Array,
): Promise<TransactionInstruction> {
  const { PublicKey, TransactionInstruction: Ix } = await import('@solana/web3.js');
  return new Ix({
    programId: new PublicKey(programId),
    keys: accounts.map((account) => ({
      pubkey: new PublicKey(account.address),
      isSigner: account.signer,
      isWritable: account.writable,
    })),
    data: Buffer.from(data),
  });
}

/**
 * Assemble a transaction and assert it fits in a packet.
 *
 * Checked here rather than discovered as a dropped packet: with an 849-byte
 * signature in the data, `withdraw_pq` has little room, and each extra account
 * key costs 33 bytes.
 */
export async function buildTransaction(
  instructions: TransactionInstruction[],
  feePayerBase58: string,
  blockhash: string,
): Promise<{ transaction: TransactionType; size: number }> {
  const { PublicKey, Transaction } = await import('@solana/web3.js');
  const transaction = new Transaction();
  transaction.feePayer = new PublicKey(feePayerBase58);
  transaction.recentBlockhash = blockhash;
  for (const ix of instructions) transaction.add(ix);

  // Measured, not computed: serialise the real wire format with the signature
  // slot zeroed. A formula would be one assumption about the format away from
  // being wrong in the direction that drops packets.
  const size = transaction.serialize({
    requireAllSignatures: false,
    verifySignatures: false,
  }).length;
  if (size > MAX_TX_BYTES) {
    throw new Error(`transaction is ${size} bytes, over the ${MAX_TX_BYTES} limit`);
  }
  return { transaction, size };
}

export const programId = (): string => PROGRAM_ID;

/** A recent blockhash, for a transaction the wallet is about to sign. */
export async function latestBlockhash(): Promise<string> {
  const result = await devnetRpc<{ value: { blockhash: string } }>(
    'getLatestBlockhash',
    [{ commitment: 'confirmed' }],
  );
  return result.value.blockhash;
}

/**
 * Submit a signed transaction and wait for it to be confirmed.
 *
 * `skipPreflight` stays false: a preflight failure comes back with the
 * program's own error, which is far more useful than a transaction that lands
 * and fails. Confirmation is polled rather than subscribed, so nothing here
 * needs a websocket.
 */
export async function sendAndConfirm(
  wire: Uint8Array,
): Promise<{ signature: string; size: number }> {
  if (wire.length > MAX_TX_BYTES) {
    throw new Error(`signed transaction is ${wire.length} bytes, over ${MAX_TX_BYTES}`);
  }
  const signature = await devnetRpc<string>('sendTransaction', [
    Buffer.from(wire).toString('base64'),
    { encoding: 'base64', preflightCommitment: 'confirmed' },
  ]);

  for (let attempt = 0; attempt < 40; attempt++) {
    const statuses = await devnetRpc<{
      value: ({ confirmationStatus: string | null; err: unknown } | null)[];
    }>('getSignatureStatuses', [[signature], { searchTransactionHistory: false }]);
    const status = statuses.value[0];
    if (status) {
      if (status.err) {
        throw new Error(
          `${signature} landed but failed: ${JSON.stringify(status.err)}`,
        );
      }
      if (
        status.confirmationStatus === 'confirmed' ||
        status.confirmationStatus === 'finalized'
      ) {
        return { signature, size: wire.length };
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 1200));
  }
  throw new Error(`${signature} was not confirmed in time`);
}

async function devnetRpc<T>(method: string, params: unknown[]): Promise<T> {
  const res = await fetch(RPC_URL, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    cache: 'no-store',
  });
  const body = (await res.json()) as { result?: T; error?: { message: string } };
  if (body.error) throw new Error(`RPC ${method}: ${body.error.message}`);
  if (body.result === undefined) throw new Error(`RPC ${method}: no result`);
  return body.result;
}
