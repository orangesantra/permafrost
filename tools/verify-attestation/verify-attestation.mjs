// Independently verify what the publisher's HTTP API serves.
//
// This is the browser's job, done from a terminal: it uses @noble/post-quantum
// rather than any Permafrost code, so nothing here trusts the Rust that
// produced the signature. Run it against a live publisher:
//
//   cd tools/verify-attestation && npm install
//   node verify-attestation.mjs http://127.0.0.1:8080
//
// It has its own package.json and imports nothing from this repo, so it is
// runnable by someone who does not trust the repo. The @noble versions match
// the ones gates/g2-mldsa holds to byte-equality with Rust.
//
// The point is C3. Verifying a signature only proves the publisher signed
// *something*; decoding the signed bytes and checking they say what the JSON
// says is what proves the API is not editorialising. A server that served an
// honest signature next to a dishonest price would pass C2 and fail C3.
import { ml_dsa65 } from '@noble/post-quantum/ml-dsa.js';
import { keccak_256 } from '@noble/hashes/sha3.js';

const base = (process.argv[2] ?? 'http://127.0.0.1:8080').replace(/\/$/, '');
let pass = 0;
let fail = 0;

function check(name, ok, detail = '') {
  if (ok) {
    pass++;
    console.log(`  ok   ${name}`);
  } else {
    fail++;
    console.log(`  FAIL ${name}${detail ? ` -- ${detail}` : ''}`);
  }
}

const hex = (b) => Buffer.from(b).toString('hex');
const unhex = (s) => Uint8Array.from(Buffer.from(s, 'hex'));

const B58 = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
function b58decode(s) {
  let n = 0n;
  for (const c of s) {
    const i = B58.indexOf(c);
    if (i < 0) throw new Error(`bad base58 character ${c}`);
    n = n * 58n + BigInt(i);
  }
  const out = [];
  while (n > 0n) {
    out.unshift(Number(n & 255n));
    n >>= 8n;
  }
  for (const c of s) {
    if (c !== '1') break;
    out.unshift(0);
  }
  return Uint8Array.from(out);
}

// The canonical PriceUpdate layout from crates/pq-core/src/lib.rs. Written out
// by hand on purpose: if the Rust layout changes without this being updated,
// C3 fails, which is the whole point of a cross-language check.
function decodePayload(bytes) {
  if (bytes.length !== 181) throw new Error(`expected 181 bytes, got ${bytes.length}`);
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    domain: new TextDecoder().decode(bytes.slice(0, 32)).replace(/\0+$/, ''),
    programId: bytes.slice(32, 64),
    feed: bytes.slice(64, 96),
    seq: v.getBigUint64(96, true),
    price: v.getBigInt64(104, true),
    expo: v.getInt32(112, true),
    liquidityUsd: v.getBigUint64(116, true),
    sourceTs: v.getBigInt64(124, true),
    publishTs: v.getBigInt64(132, true),
    nextKey: bytes.slice(140, 181),
  };
}

const eq = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

const get = async (path) => {
  const res = await fetch(`${base}${path}`);
  if (!res.ok) throw new Error(`GET ${path} -> ${res.status}`);
  return res.json();
};

console.log(`Verifying ${base} with @noble/post-quantum (no Permafrost code)\n`);

const { publisher, feeds } = await get('/feeds');
const pk = unhex(publisher.mldsa_public_key);

check(
  'C1 publisher_id is keccak256 of the served ML-DSA key',
  hex(keccak_256(pk)) === publisher.publisher_id,
  `served ${publisher.publisher_id.slice(0, 16)}..., computed ${hex(keccak_256(pk)).slice(0, 16)}...`,
);
check('C1 key is the FIPS 204 ML-DSA-65 size', pk.length === ml_dsa65.lengths.publicKey);

for (const feed of feeds) {
  console.log(`\n${feed.label}  ${feed.address}`);
  let latest;
  try {
    latest = await get(`/feeds/${feed.slug}/latest`);
  } catch (e) {
    check(`C2 ${feed.label} has an attestation`, false, String(e.message));
    continue;
  }

  const payload = unhex(latest.payload_hex);
  const sig = unhex(latest.mldsa_signature);

  check(
    `C2 ${feed.label} ML-DSA attestation verifies over the signed bytes`,
    ml_dsa65.verify(sig, payload, pk),
  );

  const d = decodePayload(payload);
  check(`C3 ${feed.label} domain tag`, d.domain === 'PERMAFROST:PRICE:v1', d.domain);
  check(
    `C3 ${feed.label} signed feed address matches the one served`,
    eq(d.feed, b58decode(latest.feed)),
  );
  check(`C3 ${feed.label} signed seq matches`, d.seq === BigInt(latest.seq));
  check(
    `C3 ${feed.label} signed price matches`,
    d.price === BigInt(latest.price_mantissa) && d.expo === latest.expo,
    `signed ${d.price}e${d.expo}, served ${latest.price_mantissa}e${latest.expo}`,
  );
  check(
    `C3 ${feed.label} signed publish_ts matches`,
    d.publishTs === BigInt(latest.publish_ts),
  );

  // A signature that still verified after the message changed would mean the
  // check above proves nothing.
  const tampered = Uint8Array.from(payload);
  tampered[104] ^= 1; // lowest byte of the price
  check(
    `C4 ${feed.label} a one-bit price change is rejected`,
    !ml_dsa65.verify(sig, tampered, pk),
  );

  // Every signature spends one Winternitz position. A gap in seq would mean a
  // position was skipped; a repeat would mean one was used twice, which is the
  // single unrecoverable failure in this design.
  const { points } = await get(`/feeds/${feed.slug}/history?limit=200`);
  const seqs = points.map((p) => Number(p.seq));
  const consecutive = seqs.every((s, i) => i === 0 || seqs[i - 1] === s + 1);
  check(
    `C5 ${feed.label} key positions run consecutively (${seqs.length} records, seq ${seqs.at(-1)}..${seqs[0]})`,
    consecutive && new Set(seqs).size === seqs.length,
    seqs.join(','),
  );
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
