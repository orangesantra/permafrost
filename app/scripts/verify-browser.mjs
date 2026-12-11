/**
 * Does a transaction built and signed in the browser actually land on devnet?
 *
 * Everything the other suites do stops at `simulateTransaction`, which commits
 * nothing -- so until this script ran, no browser-built transaction had ever
 * landed. This drives the real dev server through the real UI with a headless
 * Chromium and asserts four confirmations on devnet.
 *
 * The only substitution is the wallet extension. `window.solana` is replaced by
 * a stub implementing the `Injected` contract in `src/lib/wallet.ts` -- the
 * three members the app actually uses -- so the app cannot tell the difference.
 * The private key stays in node: the page asks for a signature over
 * `tx.serializeMessage()` through an exposed binding and never sees the key.
 *
 * This spends real devnet SOL and opens a real vault. It also consumes exactly
 * one Winternitz key position (seq 0 -> 1). Never point it at a vault twice:
 * two signatures at one position let anyone forge a third.
 *
 * Not in package.json on purpose. It needs three packages that are not in the
 * app's dependency graph, plus a Chromium. Node resolves a bare `import` from
 * the *script's* own directory, not the working directory, so copy it next to
 * the install -- running it in place from app/scripts/ fails with
 * ERR_MODULE_NOT_FOUND no matter where you cd to first:
 *
 *   mkdir -p /tmp/bt && cd /tmp/bt && npm init -y
 *   npm i playwright-core tweetnacl bs58
 *   npx playwright install chromium        # or point CHROME_BIN at one you have
 *   cp <repo>/app/scripts/verify-browser.mjs .
 *
 *   TEST_KEYPAIR=/path/to/funded-devnet-keypair.json \
 *   BASE_URL=http://localhost:3000 \
 *   CHROME_BIN=/path/to/chrome-headless-shell \
 *   node verify-browser.mjs
 *
 * CHROME_LIBS is optional: a colon-separated LD_LIBRARY_PATH, for a Chromium
 * whose system libraries (libnspr4, libnss3, libasound2) are unpacked somewhere
 * local rather than installed.
 */
import { chromium } from 'playwright-core';
import nacl from 'tweetnacl';
import bs58 from 'bs58';
import { readFileSync } from 'node:fs';

const KEYPAIR = process.env.TEST_KEYPAIR;
const BASE = process.env.BASE_URL ?? 'http://localhost:3000';
const CHROME = process.env.CHROME_BIN;
const LIBS = process.env.CHROME_LIBS;
const PASSWORD = 'browser-test-password';

if (!KEYPAIR) {
  console.error('TEST_KEYPAIR is required: a funded devnet keypair JSON.');
  process.exit(2);
}

const secret = Uint8Array.from(JSON.parse(readFileSync(KEYPAIR, 'utf8')));
const address = bs58.encode(nacl.sign.keyPair.fromSecretKey(secret).publicKey);
console.log('stub wallet:', address);

const browser = await chromium.launch({
  executablePath: CHROME,
  env: LIBS ? { ...process.env, LD_LIBRARY_PATH: LIBS } : process.env,
  args: ['--no-sandbox', '--disable-dev-shm-usage'],
});
const page = await browser.newPage();

page.on('pageerror', (e) => console.log('  [pageerror]', String(e).slice(0, 300)));

// Signing happens here, in node. The page only ever sees bytes.
await page.exposeFunction('__signMessageB64', (b64) =>
  Buffer.from(nacl.sign.detached(new Uint8Array(Buffer.from(b64, 'base64')), secret)).toString(
    'base64',
  ),
);

await page.addInitScript((addr) => {
  const publicKeyLike = { toString: () => addr };
  window.solana = {
    isPhantom: true,
    publicKey: publicKeyLike,
    async connect() {
      return { publicKey: publicKeyLike };
    },
    async disconnect() {},
    async signTransaction(tx) {
      // Fill the signature slot the compiler already reserved for the fee payer,
      // which is what every wallet does.
      const msg = tx.serializeMessage();
      const b64 = btoa(String.fromCharCode(...new Uint8Array(msg)));
      const sigB64 = await window.__signMessageB64(b64);
      tx.addSignature(
        tx.feePayer,
        Uint8Array.from(atob(sigB64), (c) => c.charCodeAt(0)),
      );
      return tx;
    },
  };
}, address);

const seen = new Set();

/** Wait for the page's own success notice, and return the signature it links to. */
async function awaitSignature(what, timeout = 120_000) {
  const started = Date.now();
  for (;;) {
    for (const link of await page.locator('a[href*="explorer.solana.com/tx/"]').all()) {
      const sig = (await link.getAttribute('href'))?.match(
        /\/tx\/([1-9A-HJ-NP-Za-km-z]+)/,
      )?.[1];
      if (sig && !seen.has(sig)) {
        seen.add(sig);
        console.log(`  ${what}: CONFIRMED ${sig}`);
        return sig;
      }
    }
    if (Date.now() - started > timeout) {
      const body = (await page.locator('body').textContent()).replace(/\s+/g, ' ');
      throw new Error(`${what} never confirmed. Page said: ${body.slice(0, 600)}`);
    }
    await page.waitForTimeout(1000);
  }
}

const click = (name) => page.getByRole('button', { name, exact: false }).first().click();

console.log(`\n1. open ${BASE}/vault`);
await page.goto(`${BASE}/vault`, { waitUntil: 'networkidle', timeout: 60_000 });

console.log('2. connect');
// The app calls connect({onlyIfTrusted}) on mount and the stub always agrees,
// so the button is usually already gone.
const connect = page.getByRole('button', { name: 'Connect wallet', exact: false });
if (await connect.count()) await connect.first().click();
await page.waitForTimeout(1500);
if (!(await page.locator('body').textContent()).includes(address.slice(0, 6))) {
  throw new Error('the app never showed the stub wallet address');
}

console.log('3. create a vault');
await click('Create a vault');
await page.waitForTimeout(500);
await click('Generate the recovery phrase');
await page.waitForTimeout(1500);
await page.locator('input[type="checkbox"]').first().check();
const pw = page.locator('input[type="password"]');
await pw.nth(0).fill(PASSWORD);
await pw.nth(1).fill(PASSWORD);
await click('Open the vault');
const openSig = await awaitSignature('open_vault');

console.log('4. deposit 0.2 SOL');
await page.locator('input[placeholder="SOL"]').nth(0).fill('0.2');
await click('Deposit');
const depositSig = await awaitSignature('deposit');

console.log('5. spend 0.05 SOL with the wallet');
await page.waitForTimeout(2000);
await page.locator('input[placeholder="SOL"]').nth(1).fill('0.05');
await click('Withdraw');
const hotSig = await awaitSignature('withdraw_ed25519');

console.log('6. unlock the encrypted phrase');
await page.locator('input[placeholder="Password"]').first().fill(PASSWORD);
await click('Unlock');
await page.waitForTimeout(3000);

console.log('7. spend 0.02 SOL with the 24-word phrase (WASM Winternitz)');
await page.locator('input[placeholder="Destination address"]').first().fill(address);
await page.locator('input[placeholder="SOL"]').last().fill('0.02');
await page.getByRole('button', { name: /^Withdraw \(/ }).first().click();
const pqSig = await awaitSignature('withdraw_pq', 180_000);

await browser.close();
console.log('\nRESULT');
console.log(JSON.stringify({ wallet: address, openSig, depositSig, hotSig, pqSig }, null, 2));
