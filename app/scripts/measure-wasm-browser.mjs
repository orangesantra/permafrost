/**
 * How long does a Winternitz signature take inside a real browser?
 *
 * The last unticked row in docs/measurements.md. The existing figure was
 * measured on the node target; this runs the same work in Chromium, through the
 * same /pq/ bundle the page loads.
 *
 * Nothing here is broadcast, and every signature is made at a distinct key
 * position, so no position is ever signed twice.
 *
 * Same prerequisites as `verify-browser.mjs`, and the same caveat that node
 * resolves a bare import from the script's own directory, so copy it next to
 * the install rather than running it in place:
 *
 *   mkdir -p /tmp/bt && cd /tmp/bt && npm init -y && npm i playwright-core
 *   npx playwright install chromium        # or point CHROME_BIN at one you have
 *   cp <repo>/app/scripts/measure-wasm-browser.mjs .
 *
 *   BASE_URL=http://localhost:3000 CHROME_BIN=/path/to/chrome-headless-shell \
 *   N=300 node measure-wasm-browser.mjs
 *
 * It needs no keypair and sends nothing, so it is safe to run against any
 * instance of the app.
 */
import { chromium } from 'playwright-core';

const BASE = process.env.BASE_URL ?? 'http://localhost:3000';
const N = Number(process.env.N ?? 300);

const browser = await chromium.launch({
  executablePath: process.env.CHROME_BIN,
  env: process.env.CHROME_LIBS
    ? { ...process.env, LD_LIBRARY_PATH: process.env.CHROME_LIBS }
    : process.env,
  args: ['--no-sandbox', '--disable-dev-shm-usage'],
});
const page = await browser.newPage();
page.on('pageerror', (e) => console.log('  [pageerror]', String(e).slice(0, 300)));
await page.goto(`${BASE}/vault`, { waitUntil: 'networkidle', timeout: 60_000 });

const result = await page.evaluate(async (n) => {
  const mod = await import('/pq/pq_wasm.js');
  await mod.default({ module_or_path: '/pq/pq_wasm_bg.wasm' });

  const phrase = mod.generate_recovery_phrase();
  const seed = mod.recovery_phrase_to_seed(phrase);
  const domain = mod.vault_domain('SOL/USD');
  const hex32 = (fill) => fill.repeat(32);
  const programId = hex32('11');
  const vault = hex32('22');
  const destination = hex32('33');

  // Warm up: first call pays for instantiation and JIT, which is not what the
  // figure is meant to describe.
  for (let i = 0; i < 10; i++) {
    mod.sign_withdraw_sol_json(seed, domain, programId, vault, String(i), '1000000', destination);
  }

  const times = [];
  const trials = [];
  for (let i = 0; i < n; i++) {
    const t0 = performance.now();
    const json = mod.sign_withdraw_sol_json(
      seed, domain, programId, vault, String(1000 + i), '1000000', destination,
    );
    times.push(performance.now() - t0);
    trials.push(JSON.parse(json).trial);
  }

  // One verify, so the timed signatures are known to be real signatures.
  const sample = JSON.parse(
    mod.sign_withdraw_sol_json(seed, domain, programId, vault, '999999', '1000000', destination),
  );
  const verified = mod.wots_verify(sample.verifying_key, sample.digest, sample.signature);

  const sorted = [...times].sort((a, b) => a - b);
  const q = (p) => sorted[Math.min(sorted.length - 1, Math.floor(p * sorted.length))];
  const sum = (a) => a.reduce((x, y) => x + y, 0);
  const tSorted = [...trials].sort((a, b) => a - b);
  return {
    userAgent: navigator.userAgent,
    build: mod.build_info(),
    n,
    verified,
    mean: sum(times) / times.length,
    p50: q(0.5), p95: q(0.95), min: sorted[0], max: sorted[sorted.length - 1],
    trialMean: sum(trials) / trials.length,
    trialP95: tSorted[Math.floor(0.95 * tSorted.length)],
    trialMax: tSorted[tSorted.length - 1],
  };
}, N);

await browser.close();
const ms = (x) => `${x.toFixed(2)} ms`;
console.log('user agent :', result.userAgent);
console.log('build      :', result.build);
console.log('signatures :', result.n, '| a sample signature verifies:', result.verified);
console.log('mean       :', ms(result.mean));
console.log('p50 / p95  :', ms(result.p50), '/', ms(result.p95));
console.log('min / max  :', ms(result.min), '/', ms(result.max));
console.log('salt trials: mean %s, p95 %s, max %s (cap 4,096)',
  result.trialMean.toFixed(1), result.trialP95, result.trialMax);
console.log('\nJSON', JSON.stringify(result));
