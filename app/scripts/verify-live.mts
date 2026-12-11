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
import { ml_dsa65 } from '@noble/post-quantum/ml-dsa.js';
import { keccak_256 } from '@noble/hashes/sha3.js';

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

/**
 * Fetch an attestation and the account it should describe, close enough
 * together to compare.
 *
 * A retry is needed because the publisher records an attestation only after
 * its transaction confirms: in the window between those two the account is a
 * position ahead of the newest attestation on offer, and nothing is wrong.
 * Sampling again picks up the record. This is a real window, not a
 * theoretical one -- before the retry existed, three of four runs reported a
 * mismatch here.
 */
async function sample(slug: string, attempts = 3) {
  let last!: Awaited<ReturnType<typeof once>>;
  for (let i = 0; i < attempts; i++) {
    last = await once(slug);
    if (last.verification.checks.find((c) => c.id === 'chain')?.state !== 'stale') {
      return { ...last, retries: i };
    }
  }
  return { ...last, retries: attempts };
}

async function once(slug: string) {
  const [attestation, recent] = await Promise.all([
    api.latest(slug),
    api.history(slug, 2, true),
  ]);
  const chainFeed = await readFeed(attestation.feed);
  // The key that signed this update is the one the previous update committed
  // to; the chain has already rotated past it.
  const previous = recent.points[1]?.payload_hex;
  const signingKeyHex = previous
    ? hex(decodePayload(unhex(previous)).nextKey)
    : undefined;
  return {
    attestation,
    chainFeed,
    signingKeyHex,
    verification: verifyAttestation({
      attestation,
      feed: chainFeed,
      signingKeyHex,
      wotsVerify,
    }),
  };
}

for (const feed of feeds) {
  console.log(feed.label);
  const { attestation, chainFeed, signingKeyHex, verification: good, retries } =
    await sample(feed.slug);
  check(`${feed.label}: feed account read from devnet`, chainFeed !== null);
  if (retries) {
    console.log(
      `  note the account was ahead of the newest attestation; re-sampled ${retries}x`,
    );
  }

  const chain = good.checks.find((c) => c.id === 'chain');
  if (chain?.state === 'stale') {
    // Still superseded after three samples. That is the publisher outpacing
    // the reader, not a verification failure, so it is reported rather than
    // counted either way.
    console.log(`  note ${feed.label}: chain comparison skipped -- ${chain.detail}`);
    for (const c of good.checks) {
      if (c.id !== 'chain') check(`${feed.label}: ${c.id}`, c.ok, c.detail);
    }
  } else {
    for (const c of good.checks) check(`${feed.label}: ${c.id}`, c.ok, c.detail);
  }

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

// The three ways the chain comparison can land, forced rather than waited for.
//
// The real distinction -- superseded is not a mismatch -- only shows up when
// the publisher lands an update between the two reads above, which is luck. A
// suite that waits for luck proves nothing on the runs where luck does not
// arrive, so the states are constructed here from a real attestation and a
// real account.
console.log('Chain comparison states, forced');
{
  const { attestation, chainFeed, signingKeyHex } = await once(feeds[0]!.slug);
  if (!chainFeed) {
    check('forced states: feed account available', false, 'RPC read failed');
  } else {
    const state = (feed: typeof chainFeed) =>
      verifyAttestation({ attestation, feed, signingKeyHex, wotsVerify }).checks.find(
        (c) => c.id === 'chain',
      );

    const current = state(chainFeed);
    check(
      'an account at the position these bytes produced is a match',
      current?.state === 'pass',
      `got ${current?.state}: ${current?.detail}`,
    );

    // One position further on: what the page sees between a landed update and
    // the publisher recording its attestation.
    const ahead = state({ ...chainFeed, seq: chainFeed.seq + 1n });
    check(
      'an account one position ahead is superseded, not a mismatch',
      ahead?.state === 'stale',
      `got ${ahead?.state}: ${ahead?.detail}`,
    );
    check(
      'and a superseded comparison does not claim to have confirmed anything',
      ahead?.ok === false,
    );
    check(
      'and it says so without accusing the publisher',
      ahead?.title === 'This attestation has been superseded' &&
        !/do not match/.test(ahead?.detail ?? ''),
      ahead?.title,
    );

    // Behind: these bytes claim a position the account never reached.
    const behind = state({ ...chainFeed, seq: chainFeed.seq - 1n });
    check(
      'an account behind these bytes is a real failure',
      behind?.state === 'fail',
      `got ${behind?.state}: ${behind?.detail}`,
    );

    // At the right position with the wrong price: the case that must stay red.
    const wrongPrice = state({ ...chainFeed, price: chainFeed.price + 1n });
    check(
      'the right position with a different price is still a failure',
      wrongPrice?.state === 'fail' && /signed price/.test(wrongPrice.detail),
      `got ${wrongPrice?.state}: ${wrongPrice?.detail}`,
    );
  }
  console.log('');
}

// The publisher-identity binding, forced.
//
// `publisher_id` on the feed account is keccak256 of the publisher's ML-DSA key,
// and the page recomputes it from the key it was *served*. That binding is the
// only thing standing between a real attestation and a forged one that is
// internally consistent: an attacker who serves their own ML-DSA key and signs
// the same payload with it produces an attestation whose ML-DSA check passes.
// Nothing tested the branch that catches it, so it is constructed here with a
// genuine keypair rather than a corrupted key -- a corrupted key would fail the
// signature check too, and prove nothing about the binding.
console.log('Publisher identity binding, forced');
{
  const { attestation, chainFeed, signingKeyHex } = await once(feeds[0]!.slug);
  if (!chainFeed) {
    check('forced identity: feed account available', false, 'RPC read failed');
  } else {
    const impostor = ml_dsa65.keygen();
    const payload = unhex(attestation.payload_hex);
    const forged = {
      ...attestation,
      mldsa_public_key: hex(impostor.publicKey),
      mldsa_signature: hex(ml_dsa65.sign(payload, impostor.secretKey)),
    };
    const checks = verifyAttestation({
      attestation: forged,
      feed: chainFeed,
      signingKeyHex,
      wotsVerify,
    }).checks;
    const at = (id: string) => checks.find((c) => c.id === id);

    // The forgery has to be a real forgery, or the next assertion is hollow.
    check(
      'a substituted ML-DSA key signs the same payload convincingly',
      at('mldsa')?.state === 'pass',
      `mldsa check says ${at('mldsa')?.state}: ${at('mldsa')?.detail}`,
    );
    check(
      'and the publisher-identity check is what rejects it',
      at('publisher')?.state === 'fail',
      `publisher check says ${at('publisher')?.state}: ${at('publisher')?.detail}`,
    );
    check(
      'and it names the mismatch rather than blaming the signature',
      /does not match the on-chain publisher ID/.test(at('publisher')?.title ?? ''),
      at('publisher')?.title,
    );
    check(
      'the verification as a whole does not pass',
      verifyAttestation({ attestation: forged, feed: chainFeed, signingKeyHex, wotsVerify })
        .checks.every((c) => c.ok) === false,
    );

    // The honest key still binds, against the same account.
    check(
      'the real key still matches the id the feed account stores',
      hex(keccak_256(unhex(attestation.mldsa_public_key))) === chainFeed.publisherId,
    );

    // An unreadable account is not a mismatch: it is an unknown, and saying
    // "does not match" there would accuse the publisher of an RPC failure.
    const noFeed = verifyAttestation({ attestation, feed: null, signingKeyHex, wotsVerify }).checks.find(
      (c) => c.id === 'publisher',
    );
    check(
      'an unreadable feed account is reported as unknown, not as a mismatch',
      noFeed?.ok === false && /Could not read the feed account/.test(noFeed?.title ?? ''),
      noFeed?.title,
    );
  }
  console.log('');
}

console.log(`${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
