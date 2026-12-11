/**
 * Verifying an attestation in the browser.
 *
 * The split of who checks what is deliberate:
 *
 * - **ML-DSA and the publisher identity** are checked with `@noble/post-quantum`
 *   and `@noble/hashes`, implementations independent of the Rust that produced
 *   the signature. Verifying our own signature with our own code would prove
 *   very little; `gates/g2-mldsa` holds the two to byte-equality.
 * - **The payload layout** is decoded here, by hand, from the definition in
 *   `crates/pq-core/src/lib.rs`. That makes this a third implementation
 *   alongside the Rust decoder and `tools/verify-attestation`. If a field ever
 *   moves, `pq-core`'s own round-trip test fails first and these fail loudly
 *   after — which is the point of not sharing the code.
 * - **The Winternitz signature** is checked with our wasm, because no
 *   third-party library implements this scheme.
 *
 * The check that matters most is `payloadMatchesChain`. Verifying a signature
 * only proves the publisher signed *something*; comparing the signed bytes
 * against the feed account proves the chain accepted this exact payload.
 */
import { ml_dsa65 } from '@noble/post-quantum/ml-dsa.js';
import { keccak_256 } from '@noble/hashes/sha3.js';

import type { Attestation } from './api';
import type { Feed } from './chain';
import { b58decode, hex, unhex } from './hex';

export const PRICE_MSG_LEN = 181;
export const DOMAIN_PRICE = 'PERMAFROST:PRICE:v1';

export type DecodedPayload = {
  domain: string;
  programId: Uint8Array;
  feed: Uint8Array;
  seq: bigint;
  price: bigint;
  expo: number;
  liquidityUsd: bigint;
  sourceTs: bigint;
  publishTs: bigint;
  nextKey: Uint8Array;
};

/** Decode the canonical signed bytes. Offsets mirror `pq_core::PriceUpdate`. */
export function decodePayload(bytes: Uint8Array): DecodedPayload {
  if (bytes.length !== PRICE_MSG_LEN) {
    throw new Error(`payload is ${bytes.length} bytes, expected ${PRICE_MSG_LEN}`);
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    domain: new TextDecoder().decode(bytes.subarray(0, 32)).replace(/\0+$/, ''),
    programId: bytes.subarray(32, 64),
    feed: bytes.subarray(64, 96),
    seq: view.getBigUint64(96, true),
    price: view.getBigInt64(104, true),
    expo: view.getInt32(112, true),
    liquidityUsd: view.getBigUint64(116, true),
    sourceTs: view.getBigInt64(124, true),
    publishTs: view.getBigInt64(132, true),
    nextKey: bytes.subarray(140, 181),
  };
}

/** Exact decimal rendering of `mantissa * 10^expo`. Never via a float. */
export function formatPrice(mantissa: bigint, expo: number): string {
  const negative = mantissa < 0n;
  const digits = (negative ? -mantissa : mantissa).toString();
  let body: string;
  if (expo >= 0) {
    body = digits + '0'.repeat(Math.min(expo, 32));
  } else {
    const places = -expo;
    const padded = digits.padStart(places + 1, '0');
    body = `${padded.slice(0, padded.length - places)}.${padded.slice(padded.length - places)}`;
  }
  return negative ? `-${body}` : body;
}

export type Check = {
  id: string;
  title: string;
  detail: string;
  ok: boolean;
  /**
   * `stale` is not a failure. A check can be unable to reach a verdict without
   * anything being wrong: an attestation the chain has already published past
   * cannot be confirmed against *current* account state, because that state
   * describes a later update. Reporting that as `fail` accuses the publisher of
   * forgery for doing its job, so the two are distinguished.
   */
  state: 'pass' | 'fail' | 'stale';
};

export type Verification = {
  checks: Check[];
  allOk: boolean;
  decoded: DecodedPayload | null;
  /** Keccak-256 of the payload: the digest the Winternitz signature covers. */
  digest: string;
};

const eq = (a: Uint8Array, b: Uint8Array) =>
  a.length === b.length && a.every((x, i) => x === b[i]);

export type VerifyInput = {
  attestation: Attestation;
  /** The feed account, read from a validator. Null if it could not be read. */
  feed: Feed | null;
  /**
   * The key that signed this update: the `next_key` the *previous* attestation
   * committed to. Winternitz keys rotate, so the chain no longer holds it.
   */
  signingKeyHex?: string;
  /** `wots_verify` from pq-wasm. Omitted means that check is skipped. */
  wotsVerify?: (key: string, digest: string, signature: string) => boolean;
  /** Flip one byte of the price, to show the rejection the chain would give. */
  tamper?: boolean;
};

export function verifyAttestation(input: VerifyInput): Verification {
  const { attestation: a, feed, signingKeyHex, wotsVerify, tamper } = input;
  const checks: Check[] = [];

  let payload = unhex(a.payload_hex);
  if (tamper) {
    // Byte 104 is the lowest byte of the price mantissa: the smallest change
    // that alters what was quoted.
    payload = Uint8Array.from(payload);
    payload[104] ^= 1;
  }

  const pk = unhex(a.mldsa_public_key);
  const mldsaOk = ml_dsa65.verify(unhex(a.mldsa_signature), payload, pk);
  checks.push({
    id: 'mldsa',
    title: mldsaOk
      ? 'ML-DSA-65 signature verified in your browser'
      : 'ML-DSA-65 signature rejected',
    detail: mldsaOk
      ? 'Checked with @noble/post-quantum, an implementation independent of the signer.'
      : 'One changed byte and the signature no longer matches the payload.',
    ok: mldsaOk,
    state: mldsaOk ? 'pass' : 'fail',
  });

  const computedId = hex(keccak_256(pk));
  const chainId = feed?.publisherId;
  const idOk = chainId !== undefined && computedId === chainId;
  checks.push({
    id: 'publisher',
    title: idOk
      ? 'Publisher key matches the on-chain publisher ID'
      : chainId === undefined
        ? 'Could not read the feed account'
        : 'Publisher key does not match the on-chain publisher ID',
    detail:
      chainId === undefined
        ? 'The chain check needs the feed account; the RPC read failed.'
        : `keccak256 of the served ML-DSA key is ${computedId.slice(0, 16)}…, and the feed account stores ${chainId.slice(0, 16)}….`,
    ok: idOk,
    state: idOk ? 'pass' : 'fail',
  });

  let decoded: DecodedPayload | null = null;
  let digest = '';
  try {
    decoded = decodePayload(payload);
    digest = hex(keccak_256(payload));
  } catch {
    decoded = null;
  }

  // The strongest check available to a page: after an update at position N the
  // program stores seq = N+1 and current_key = the key this payload committed
  // to. If both match, the chain accepted these exact bytes.
  let chainMatch = false;
  let chainState: Check['state'] = 'fail';
  let chainTitle = 'The signed bytes do not match the feed account';
  let chainDetail = 'The payload could not be decoded.';
  if (decoded && feed) {
    // These two are never explained by the feed moving on, so they are checked
    // first: a wrong domain or a wrong feed address is a real failure whatever
    // position the account is at.
    const domainOk = decoded.domain === DOMAIN_PRICE;
    const feedOk = eq(decoded.feed, b58decode(a.feed));
    // After an update at position N the program stores seq = N + 1.
    //
    // `BigInt(1)` rather than `1n`, which looks like a pointless detour and is
    // not: with the literal here, `next build` dies during "Collecting page
    // data" with `TypeError: Cannot mix BigInt and other types` and no stack,
    // no file and no line, while this same module runs correctly under `next
    // dev`, under both React server renderers, and in every test. Something in
    // the production pipeline tries to fold the literal. Found by bisecting
    // commits, not by reading the error. Do not "simplify" this back.
    const expected = decoded.seq + BigInt(1);
    if (!domainOk || !feedOk) {
      chainDetail = [
        !domainOk && `domain is ${decoded.domain || 'empty'}`,
        !feedOk && 'the signed feed address is a different account',
      ]
        .filter(Boolean)
        .join('; ');
    } else if (feed.seq > expected) {
      // The publisher records an attestation only once its transaction
      // confirms, so between a landed update and its record the account is a
      // position ahead of the newest attestation on offer. Nothing is wrong;
      // this payload simply cannot be checked against state that has moved on.
      chainState = 'stale';
      chainTitle = 'This attestation has been superseded';
      chainDetail = `The account is at seq ${feed.seq}, past the ${expected} these bytes produced, so it now describes a later update and cannot confirm this one. The signature checks above still hold. Reload to compare the newest attestation.`;
    } else if (feed.seq < expected) {
      chainDetail = `the account is at seq ${feed.seq}, behind the ${expected} these bytes claim to have produced, so the program never accepted them`;
    } else {
      // Every field the program stored, not just the rotation. Comparing only
      // seq and the next key would leave a changed *price* matching, which is
      // the one thing a forged attestation would change.
      const keyOk = hex(decoded.nextKey) === feed.currentKey;
      const priceOk = decoded.price === feed.price && decoded.expo === feed.expo;
      const extrasOk =
        decoded.liquidityUsd === feed.liquidityUsd &&
        decoded.sourceTs === feed.sourceTs &&
        decoded.publishTs === feed.publishTs;
      chainMatch = keyOk && priceOk && extrasOk;
      if (chainMatch) {
        chainState = 'pass';
        chainTitle = 'The signed bytes are what the program accepted';
        chainDetail = `The feed account stores ${formatPrice(feed.price, feed.expo)} at seq ${feed.seq}, holding the key these bytes committed to — so the program accepted exactly this payload.`;
      } else {
        chainDetail = [
          !keyOk && 'the committed next key is not the one stored',
          !priceOk &&
            `the signed price is ${formatPrice(decoded.price, decoded.expo)} but the account stores ${formatPrice(feed.price, feed.expo)}`,
          !extrasOk && 'a signed timestamp or liquidity figure differs',
        ]
          .filter(Boolean)
          .join('; ');
      }
    }
  } else if (decoded && !feed) {
    chainDetail = 'The chain check needs the feed account; the RPC read failed.';
  }
  checks.push({
    id: 'chain',
    title: chainTitle,
    detail: chainDetail,
    ok: chainMatch,
    state: chainState,
  });

  if (wotsVerify && signingKeyHex && digest) {
    let wotsOk = false;
    let reason = '';
    try {
      wotsOk = wotsVerify(signingKeyHex, digest, a.wots_signature);
    } catch (error) {
      reason = String(error);
    }
    checks.push({
      id: 'wots',
      title: wotsOk
        ? 'Winternitz signature verified locally'
        : 'Winternitz signature rejected',
      detail:
        reason ||
        (wotsOk
          ? 'Recomputed against the one-time key the previous update committed to — the same check the program runs.'
          : 'The signature does not cover this digest, so the program would reject it too.'),
      ok: wotsOk,
      state: wotsOk ? 'pass' : 'fail',
    });
  }

  return {
    checks,
    allOk: checks.every((c) => c.ok),
    decoded,
    digest,
  };
}
