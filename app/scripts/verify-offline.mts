/**
 * Prove /oracle still shows real data when the publisher is unreachable.
 *
 *     npm run verify:offline
 *
 * Two different failures this catches:
 *
 *  1. **The fallback list is wrong.** Feed addresses are derived from the
 *     signing seed, so the browser cannot check them. A wrong address would
 *     read *some* account and render whatever it decoded — stale or foreign
 *     data presented as this oracle's. Every address here is read from devnet
 *     and must decode to a Feed whose `publisher_id` is ours.
 *
 *  2. **The list drifted from the publisher.** feeds.toml changes, nobody
 *     regenerates, and the offline page quietly serves a feed set that no
 *     longer exists. Checked only when the publisher is reachable, so this
 *     script still works with it down — which is the state it is about.
 */
import { FALLBACK_FEEDS, FALLBACK_PUBLISHER_ID } from '../src/lib/feedFallback.js';
import { readFeed } from '../src/lib/chain.js';
import { formatPrice } from '../src/lib/attestation.js';
import { API_BASE } from '../src/lib/env.js';

let failures = 0;
function check(label: string, ok: boolean, detail = '') {
  if (!ok) failures += 1;
  console.log(`  ${ok ? 'ok  ' : 'FAIL'}  ${label}${detail ? `  ${detail}` : ''}`);
}

console.log(`\noffline path: ${FALLBACK_FEEDS.length} fallback feeds against devnet`);
check('the list is not empty', FALLBACK_FEEDS.length > 0);

const now = Math.floor(Date.now() / 1000);
for (const f of FALLBACK_FEEDS) {
  const feed = await readFeed(f.address);
  if (!feed) {
    check(`${f.slug} exists on chain`, false, f.address);
    continue;
  }
  // The decisive one: a wrong address would still decode if it happened to be
  // 166 bytes, but it would not carry our publisher id.
  check(
    `${f.slug} belongs to this publisher`,
    feed.publisherId === FALLBACK_PUBLISHER_ID,
    feed.publisherId === FALLBACK_PUBLISHER_ID
      ? ''
      : `got ${feed.publisherId.slice(0, 16)}…`,
  );
  check(
    `${f.slug} has a price the page can render`,
    feed.price > 0n,
    `${formatPrice(feed.price, feed.expo)} at seq ${feed.seq}`,
  );
  // seq is the key position. Zero would mean nothing was ever published, and
  // the page would render an empty oracle as if it were live.
  check(`${f.slug} has published at least once`, feed.seq > 0n);
  const age = now - Number(feed.publishTs);
  console.log(`        last update ${age}s ago`);
}

console.log('\ndrift: fallback list vs the running publisher');
try {
  const res = await fetch(`${API_BASE}/feeds`, { signal: AbortSignal.timeout(8000) });
  if (!res.ok) throw new Error(`${res.status}`);
  const live = (await res.json()) as {
    publisher: { publisher_id: string };
    feeds: { slug: string; address: string }[];
  };
  check(
    'publisher id matches',
    live.publisher.publisher_id === FALLBACK_PUBLISHER_ID,
  );
  check('feed count matches', live.feeds.length === FALLBACK_FEEDS.length,
    `live ${live.feeds.length}, fallback ${FALLBACK_FEEDS.length}`);
  for (const l of live.feeds) {
    const mine = FALLBACK_FEEDS.find((f) => f.slug === l.slug);
    check(`${l.slug} address matches`, mine?.address === l.address,
      mine ? '' : 'missing from fallback');
  }
  if (failures > 0) {
    console.log('\n  regenerate with: node scripts/gen-feed-fallback.mjs');
  }
} catch (e) {
  console.log(
    `  skipped  publisher unreachable (${e instanceof Error ? e.message : e}).\n` +
      '           That is the state this page is built for, so it is not a failure —\n' +
      '           but drift cannot be checked without it.',
  );
}

console.log(failures === 0 ? '\nall checks passed\n' : `\n${failures} FAILED\n`);
process.exit(failures === 0 ? 0 : 1);
