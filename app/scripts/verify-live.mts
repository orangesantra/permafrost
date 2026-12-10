/**
 * Run the Oracle page's own verification against a live publisher and devnet.
 *
 * This is the page's logic, not a reimplementation of it: it imports the same
 * `verifyAttestation` the browser runs. A green run means the page would show
 * every badge passing, and that flipping a byte would show them failing.
 *
 *   cd app && npm run verify:live
 *
 * Needs the API running (`cd services/oracle-publisher && cargo run -- serve`)
 * and `npm run wasm` done, for the Winternitz check.
 */
import { createRequire } from 'node:module';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

import { api } from '../src/lib/api.js';
import { decodePayload, verifyAttestation } from '../src/lib/attestation.js';
import { readFeed } from '../src/lib/chain.js';
import { hex, unhex } from '../src/lib/hex.js';

let pass = 0;
let fail = 0;
const check = (name: string, ok: boolean, detail = '') => {
  if (ok) {
    pass++;
    console.log(`  ok   ${name}`);
  } else {
    fail++;
    console.log(`  FAIL ${name}${detail ? ` -- ${detail}` : ''}`);
  }
};

// The wasm is only needed for the Winternitz check. Node needs the `nodejs`
// target, which the browser cannot use, so build it on demand rather than
// shipping a second copy in public/.
const require = createRequire(import.meta.url);
const nodePkg = join(import.meta.dirname, '..', '.wasm-node', 'pq_wasm.js');
let wotsVerify:
  | ((key: string, digest: string, signature: string) => boolean)
  | undefined;
if (existsSync(nodePkg)) {
  wotsVerify = (require(nodePkg) as { wots_verify: typeof wotsVerify }).wots_verify;
} else {
  console.log(
    `note: ${nodePkg} is missing, so the Winternitz check is skipped.\n` +
      '      Build it with: wasm-pack build --target nodejs --out-dir app/.wasm-node ' +
      '--out-name pq_wasm --release pq-wasm\n',
  );
}

const { publisher, feeds } = await api.feeds();
console.log(
  `publisher ${publisher.publisher_id.slice(0, 12)}…, ${feeds.length} feeds\n`,
);

for (const feed of feeds) {
  console.log(feed.label);
  const [attestation, recent] = await Promise.all([
    api.latest(feed.slug),
    api.history(feed.slug, 2, true),
  ]);
  const chainFeed = await readFeed(attestation.feed);
  check(`${feed.label}: feed account read from devnet`, chainFeed !== null);

  // The key that signed this update is the one the previous update committed
  // to; the chain has already rotated past it.
  const previous = recent.points[1]?.payload_hex;
  const signingKeyHex = previous
    ? hex(decodePayload(unhex(previous)).nextKey)
    : undefined;

  const good = verifyAttestation({
    attestation,
    feed: chainFeed,
    signingKeyHex,
    wotsVerify,
  });
  for (const c of good.checks) check(`${feed.label}: ${c.id}`, c.ok, c.detail);

  const tampered = verifyAttestation({
    attestation,
    feed: chainFeed,
    signingKeyHex,
    wotsVerify,
    tamper: true,
  });
  const ok = (id: string) => tampered.checks.find((c) => c.id === id)?.ok;
  check(`${feed.label}: one flipped byte breaks ML-DSA`, ok('mldsa') === false);
  // This is the check that earns its keep. An earlier version compared only
  // seq and the rotated key, so a changed *price* still matched the chain and
  // the page would have shown a green "accepted on-chain" badge beside it.
  check(
    `${feed.label}: one flipped byte breaks the chain comparison`,
    ok('chain') === false,
  );
  if (wotsVerify) {
    check(`${feed.label}: one flipped byte breaks Winternitz`, ok('wots') === false);
  }
  check(
    `${feed.label}: the publisher identity is unaffected by the payload`,
    ok('publisher') === true,
  );
  console.log('');
}

console.log(`${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
