// Gate G3: sign a Winternitz vault withdrawal in WASM and compare it, byte for
// byte, against the native signer. Exits non-zero if anything differs.

import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const wasm = require('./pkg/g3.js');

const native = JSON.parse(readFileSync(process.argv[2], 'utf8'));

let failed = 0;
const check = (name, pass, detail = '') => {
  console.log(`  ${pass ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
  if (!pass) failed++;
};

console.log('\nG3: Winternitz signing in WASM vs native\n');

// Prove we are exercising the wasm build, not accidentally the native one.
const target = wasm.build_target();
check('running the wasm32 build', target === 'wasm32', `build_target() = ${target}`);

const t0 = performance.now();
const out = JSON.parse(wasm.sign_withdraw_sol_json(
  native.seed, native.domain, native.program_id, native.vault,
  native.seq, native.amount, native.destination,
));
const ms = performance.now() - t0;

// The whole point: identical inputs must give identical bytes on both targets.
// Keccak-256 is the risk — `solana-keccak-hasher` uses a syscall on SBF and the
// `sha3` crate elsewhere, so agreement is a property to verify, not assume.
for (const field of ['verifying_key', 'next_key', 'digest', 'signature', 'message']) {
  check(`${field} matches native`, out[field] === native[field],
    out[field] === native[field] ? `${out[field].length / 2} B` : `wasm ${out[field]?.slice(0, 24)}… vs native ${native[field]?.slice(0, 24)}…`);
}
check('salt trial index matches native', out.trial === native.trial, `trial ${out.trial}`);

// Sizes the on-chain verifier depends on.
check('verifying key is 41 bytes', out.verifying_key.length === 82);
check('signature is 849 bytes', out.signature.length === 1698);
check('vault message is 186 bytes', out.message.length === 372);

// Signing the same position twice must be reproducible, in the browser too:
// a retry has to be a rebroadcast, never a second signature from a one-time key.
const again = JSON.parse(wasm.sign_withdraw_sol_json(
  native.seed, native.domain, native.program_id, native.vault,
  native.seq, native.amount, native.destination,
));
check('repeat signing is byte-identical', again.signature === out.signature);

// A different amount must not reuse the same signature.
const other = JSON.parse(wasm.sign_withdraw_sol_json(
  native.seed, native.domain, native.program_id, native.vault,
  native.seq, '1', native.destination,
));
check('a different amount yields a different signature', other.signature !== out.signature);
check('...but the same position yields the same key', other.verifying_key === out.verifying_key);

console.log(`\n  signing took ${ms.toFixed(1)} ms in wasm`);

writeFileSync(process.argv[3], JSON.stringify(out, null, 2));
console.log(`\n${failed === 0 ? 'WASM MATCHES NATIVE' : `${failed} CHECK(S) FAILED`}\n`);
process.exit(failed === 0 ? 0 : 1);
