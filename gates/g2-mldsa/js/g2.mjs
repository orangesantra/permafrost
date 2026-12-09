// Gate G2: can the browser verify the publisher's ML-DSA-65 attestation?
//
// Rust signs with the `ml-dsa` crate; the frontend verifies with
// @noble/post-quantum. This script consumes Rust's vectors and checks every
// property the design depends on. Exit code is non-zero if any check fails.

import { readFileSync, writeFileSync } from 'node:fs';
import { ml_dsa65 } from '@noble/post-quantum/ml-dsa.js';
import { keccak_256 } from '@noble/hashes/sha3.js';

const v = JSON.parse(readFileSync(process.argv[2], 'utf8'));
const hex = (u8) => Buffer.from(u8).toString('hex');
const bin = (s) => Uint8Array.from(Buffer.from(s, 'hex'));

const seed = bin(v.seed);
const msg = bin(v.msg);
const rustPk = bin(v.pk);
const rustSig = bin(v.sig);

let failed = 0;
const check = (name, pass, detail = '') => {
  console.log(`  ${pass ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
  if (!pass) failed++;
};

console.log('\nG2: ML-DSA-65 interop, Rust `ml-dsa` 0.1.2 <-> @noble/post-quantum 0.8.0\n');

// --- Sizes agree with FIPS 204 ML-DSA-65 -----------------------------------
const L = ml_dsa65.lengths;
check('sizes match', L.publicKey === rustPk.length && L.signature === rustSig.length,
  `pk ${L.publicKey}B, sig ${L.signature}B`);

// --- T1: the same seed produces the same key in both languages -------------
const { publicKey, secretKey } = ml_dsa65.keygen(seed);
check('T1 keygen: same seed -> same public key', hex(publicKey) === v.pk);

// --- T2: the direction the browser actually needs --------------------------
check('T2 noble verifies the Rust signature', ml_dsa65.verify(rustSig, msg, rustPk));

// --- T3: deterministic mode is byte-identical across languages -------------
const detSig = ml_dsa65.sign(msg, secretKey, { extraEntropy: false });
check('T3 deterministic signatures are byte-identical', hex(detSig) === v.sig);

// --- T4: publisher_id = keccak256(pubkey) agrees ---------------------------
check('T4 keccak256(pubkey) matches Rust publisher_id',
  hex(keccak_256(rustPk)) === v.publisher_id);

// --- T5: noble's DEFAULT mode is hedged, so it differs but still verifies --
const hedged = ml_dsa65.sign(msg, secretKey);
check('T5 noble default (hedged) differs from deterministic',
  hex(hedged) !== v.sig, 'confirms extraEntropy:false is required to match');
check('T5 hedged signature still verifies', ml_dsa65.verify(hedged, msg, publicKey));

// --- T6: a tampered message must be rejected -------------------------------
const tampered = Uint8Array.from(msg);
tampered[tampered.length - 1] ^= 0x01;   // flip a bit in next_key
check('T6 tampered message is rejected', !ml_dsa65.verify(rustSig, tampered, rustPk));
const badSig = Uint8Array.from(rustSig);
badSig[0] ^= 0x01;
check('T6 tampered signature is rejected', !ml_dsa65.verify(badSig, msg, rustPk));

// --- T7: getPublicKey round-trips -----------------------------------------
check('T7 getPublicKey(secretKey) == publicKey',
  hex(ml_dsa65.getPublicKey(secretKey)) === v.pk);

// Hand noble's own signature back to Rust for the reverse direction.
writeFileSync(process.argv[3], JSON.stringify({
  pk: hex(publicKey), msg: v.msg, sig_deterministic: hex(detSig), sig_hedged: hex(hedged),
}, null, 2));

console.log(`\n${failed === 0 ? 'ALL CHECKS PASSED' : `${failed} CHECK(S) FAILED`}\n`);
process.exit(failed === 0 ? 0 : 1);
