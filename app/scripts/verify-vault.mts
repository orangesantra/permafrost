/**
 * Check the vault client against the program itself.
 *
 * Every signature here is produced by the same `pq-wasm` the browser runs, and
 * every transaction is **simulated** on devnet rather than sent. Simulation
 * executes the program against real account state and returns its logs, so a
 * wrong discriminator, a wrong account order or a wrong signed message fails
 * here. And because simulation does not commit, the one-time Winternitz key is
 * never consumed — which is the only way to test a one-time signature twice.
 *
 *   cd app && npm run verify:vault
 *
 * Needs `npm run wasm:node`. The devnet half also needs a vault that exists,
 * and a funded fee payer to simulate against:
 *
 *   VERIFY_FEE_PAYER=<address> npm run verify:vault
 *
 * The script prints the vault address and the exact command that opens it if it
 * is not there yet. Without `VERIFY_FEE_PAYER` the offline checks still run.
 */
import { createRequire } from 'node:module';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

import { getAccount, readFeed } from '../src/lib/chain.js';
import { connectWallet } from '../src/lib/wallet.js';
import type { PqWasm } from '../src/lib/pq.js';
import { PROGRAM_ID, RPC_URL } from '../src/lib/env.js';
import { hex, unhex } from '../src/lib/hex.js';
import { formatSol, formatUsdE6, parseSol, parseUsd } from '../src/lib/money.js';
import {
  deriveVault,
  prepareDeposit,
  prepareLockdown,
  prepareOpenVault,
  prepareWithdrawEd25519,
  prepareWithdrawPq,
  signPqAction,
} from '../src/lib/vaultFlow.js';
import {
  addressToHex,
  buildTransaction,
  COMPUTE_UNIT_LIMIT,
  decodeVault,
  encodeComputeUnitLimit,
  encodeDeposit,
  encodeLockdown,
  encodeOpenVault,
  encodeWithdrawEd25519,
  encodeWithdrawPq,
  instruction,
  MAX_TX_BYTES,
  remainingUsdE6,
  SYSTEM_PROGRAM,
  vaultAddressFromSeedHash,
  VAULT_ACCOUNT_LEN,
  WOTS_KEY_LEN,
  WOTS_SIG_LEN,
} from '../src/lib/program.js';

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

/** Anchor errors start at 6000; these are the indices in `error.rs`. */
const PROGRAM_ERROR = {
  InvalidSeq: 6000,
  InvalidSignature: 6001,
  DailyLimitExceeded: 6013,
  StalePrice: 6014,
  RentFloor: 6015,
  MathOverflow: 6016,
} as const;

/**
 * The custom program error code in a simulation result, if there is one.
 *
 * Checking the exact code is the point. An empty vault refuses every
 * withdrawal with `MathOverflow`, so a negative test that accepts *any* error
 * would pass even with signature verification removed entirely.
 */
function errorCode(result: SimResult): number | null {
  const err = result.err as
    | { InstructionError?: [number, { Custom?: number } | string] }
    | null;
  const detail = err?.InstructionError?.[1];
  if (detail && typeof detail === 'object' && typeof detail.Custom === 'number') {
    return detail.Custom;
  }
  return null;
}

// ---------------------------------------------------------------------------
// pq-wasm, node target
// ---------------------------------------------------------------------------
const require = createRequire(import.meta.url);
const nodePkg = join(import.meta.dirname, '..', '.wasm-node', 'pq_wasm.js');
if (!existsSync(nodePkg)) {
  console.error(
    `${nodePkg} is missing. Build it with:\n  cd app && npm run wasm:node`,
  );
  process.exit(1);
}
const pq = require(nodePkg) as PqWasm;

type Signed = {
  verifying_key: string;
  next_key: string;
  digest: string;
  signature: string;
  trial: number;
  message: string;
};

// The test vault's key chain. Derived from a fixed phrase so re-runs address
// the same vault and the devnet half is idempotent — and so this file contains
// no randomness that could make a failure unreproducible. A real vault's phrase
// is generated in the browser and never written down anywhere like this.
const TEST_PHRASE =
  'legal winner thank year wave sausage worth useful legal winner thank year ' +
  'wave sausage worth useful legal winner thank year wave sausage worth title';
const LABEL = 'verify-vault';
const FEED = 'DeCX7gy6ZFtDkWuP1dn8sjXLkgBbKE7uvfYq5Ra96xdB'; // SOL/USD
const DAILY_LIMIT_USD_E6 = 100_000_000n; // $100/day
const WITHDRAW_LAMPORTS = 1_000_000n; // 0.001 SOL

// ---------------------------------------------------------------------------
// Wallet shapes
//
// Wallets disagree about where the address goes after `connect()`. Phantom
// resolves with `{ publicKey }`; Solflare and others resolve with nothing and
// set it on the provider. Assuming one shape is a `TypeError` on the other, and
// that is precisely what shipped — so the handling is pinned here against every
// shape, which needs no browser.
// ---------------------------------------------------------------------------
console.log('wallet shapes');
{
  const ADDRESS = '4xHEQLjeVXiYUkQcHqEN8NTMnqCZ6SR5ojv1dnYBvDzv';
  const shapes: [string, Record<string, unknown>][] = [
    [
      'Phantom: connect() resolves with the key',
      { connect: async () => ({ publicKey: { toString: () => ADDRESS } }) },
    ],
    [
      'Solflare: connect() resolves with nothing, key on the provider',
      {
        publicKey: { toString: () => ADDRESS },
        connect: async () => undefined,
      },
    ],
    [
      'a wallet that resolves with the key as a plain string',
      { connect: async () => ({ publicKey: ADDRESS }) },
    ],
    [
      'a wallet that sets the key only once connect() resolves',
      (() => {
        const provider: Record<string, unknown> = { publicKey: null };
        provider.connect = async () => {
          provider.publicKey = { toString: () => ADDRESS };
        };
        return provider;
      })(),
    ],
  ];

  for (const [name, solana] of shapes) {
    (globalThis as { window?: unknown }).window = { solana };
    let got = '';
    try {
      got = await connectWallet();
    } catch (err) {
      got = `threw: ${err instanceof Error ? err.message : String(err)}`;
    }
    check(name, got === ADDRESS, got);
  }

  // A wallet that reports success with no address anywhere must say so, not
  // read `toString` of undefined.
  (globalThis as { window?: unknown }).window = {
    solana: { connect: async () => ({}) },
  };
  let refusal = '';
  try {
    await connectWallet();
  } catch (err) {
    refusal = err instanceof Error ? err.message : String(err);
  }
  check('a wallet with no address anywhere is reported, not a TypeError',
    /gave no address/.test(refusal), refusal);

  delete (globalThis as { window?: unknown }).window;
}

console.log('\nrecovery phrases');
{
  const fresh = pq.generate_recovery_phrase();
  check('a generated phrase has 24 words', fresh.trim().split(/\s+/).length === 24);
  check(
    'two generated phrases differ',
    pq.generate_recovery_phrase() !== pq.generate_recovery_phrase(),
  );
  check('a generated phrase round-trips to a 32-byte seed',
    unhex(pq.recovery_phrase_to_seed(fresh)).length === 32);

  // A mistyped word must be refused, not quietly derive a different seed: that
  // would open an empty vault and look exactly like lost funds.
  const words = TEST_PHRASE.split(' ');
  const typo = [...words.slice(0, 23), 'zebra'].join(' ');
  let refused = false;
  try {
    pq.recovery_phrase_to_seed(typo);
  } catch {
    refused = true;
  }
  check('a mistyped word is refused by the checksum', refused);
  check(
    'the same phrase always gives the same seed',
    pq.recovery_phrase_to_seed(TEST_PHRASE) === pq.recovery_phrase_to_seed(TEST_PHRASE),
  );
}

const seed = pq.recovery_phrase_to_seed(TEST_PHRASE);
const domain = pq.vault_domain(LABEL);

console.log('\namounts');
check('SOL parses exactly', parseSol('0.1') === 100_000_000n);
check('a lamport parses', parseSol('0.000000001') === 1n);
check('a tenth decimal place is refused', (() => {
  try { parseSol('1.0000000001'); return false; } catch { return true; }
})());
check('USD parses exactly', parseUsd('99.5') === 99_500_000n);
check('a seventh decimal place is refused', (() => {
  try { parseUsd('1.0000001'); return false; } catch { return true; }
})());
check('lamports format back', formatSol(1_500_000_000n) === '1.5');
check('a dollar amount formats with two places', formatUsdE6(100_000_000n) === '$100.00');
check('a sub-cent cap cost keeps its digits', formatUsdE6(1n) === '$0.000001');

console.log('\nkeys and addresses');
const key0 = pq.vault_key_at(seed, domain, '0');
check(`key0 is ${WOTS_KEY_LEN} bytes`, unhex(key0).length === WOTS_KEY_LEN);
check('each position has its own key', pq.vault_key_at(seed, domain, '1') !== key0);
check(
  'a different label is a different key chain',
  pq.vault_key_at(seed, pq.vault_domain('other'), '0') !== key0,
);
check('the seed prefix matches the program', pq.vault_seed_prefix() === 'vault');

const ownerForTest = process.env.VERIFY_FEE_PAYER ?? SYSTEM_PROGRAM;
const ownerHex = await addressToHex(ownerForTest);
const feedHex = await addressToHex(FEED);
const seedHash = pq.vault_seed_hash(
  key0,
  ownerHex,
  feedHex,
  DAILY_LIMIT_USD_E6.toString(),
);
const { address: vaultAddress, bump } = await vaultAddressFromSeedHash(seedHash);
check('the vault address derives', vaultAddress.length >= 32, vaultAddress);
check('the bump is in range', bump >= 0 && bump <= 255, String(bump));

// Policy is inside the address. Changing any of it must move the vault, so a
// front-runner cannot occupy it with a feed they control or a different cap.
for (const [what, altered] of [
  ['the daily limit', pq.vault_seed_hash(key0, ownerHex, feedHex, '1')],
  ['the feed', pq.vault_seed_hash(key0, ownerHex, await addressToHex(PROGRAM_ID), DAILY_LIMIT_USD_E6.toString())],
  ['the hot owner', pq.vault_seed_hash(key0, await addressToHex(FEED), feedHex, DAILY_LIMIT_USD_E6.toString())],
  ['the first key', pq.vault_seed_hash(pq.vault_key_at(seed, domain, '1'), ownerHex, feedHex, DAILY_LIMIT_USD_E6.toString())],
] as const) {
  const other = await vaultAddressFromSeedHash(altered);
  check(`changing ${what} changes the address`, other.address !== vaultAddress);
}

console.log('\ninstruction encoding');
{
  const vaultHex = await addressToHex(vaultAddress);
  const signedJson = pq.sign_withdraw_sol_json(
    seed,
    domain,
    await addressToHex(PROGRAM_ID),
    vaultHex,
    '0',
    WITHDRAW_LAMPORTS.toString(),
    ownerHex,
  );
  const signed = JSON.parse(signedJson) as Signed;

  check('the signing key is the key at this position', signed.verifying_key === key0);
  check('the next key is the key at the next position',
    signed.next_key === pq.vault_key_at(seed, domain, '1'));
  check(`the signature is ${WOTS_SIG_LEN} bytes`,
    unhex(signed.signature).length === WOTS_SIG_LEN);
  check('the signature verifies against its own digest',
    pq.wots_verify(signed.verifying_key, signed.digest, signed.signature));

  check('the digest is the Keccak of the signed message',
    pq.keccak256(signed.message) === signed.digest);

  // A one-byte change to the signed message must break it — the same rejection
  // the program performs, since the program hashes the fields it was given.
  const bytes = unhex(signed.message);
  bytes[bytes.length - WOTS_KEY_LEN - 1] ^= 0x01;
  check('a flipped byte of the message breaks the signature',
    !pq.wots_verify(signed.verifying_key, pq.keccak256(hex(bytes)), signed.signature));

  // And a lockdown signature must not authorise a withdrawal: the action
  // discriminant is covered, so the two can never be swapped.
  const lockdown = JSON.parse(
    pq.sign_lockdown_json(seed, domain, await addressToHex(PROGRAM_ID), vaultHex, '0'),
  ) as Signed;
  check('a lockdown signature does not verify a withdrawal digest',
    !pq.wots_verify(lockdown.verifying_key, signed.digest, lockdown.signature));
  check('a withdrawal signature does not verify a lockdown digest',
    !pq.wots_verify(signed.verifying_key, lockdown.digest, signed.signature));

  const open = encodeOpenVault(key0, unhex(ownerHex), DAILY_LIMIT_USD_E6);
  check('open_vault data length', open.length === 8 + WOTS_KEY_LEN + 32 + 8, String(open.length));
  check('open_vault discriminator', hex(open.subarray(0, 8)) === 'b5f8e44306af25a7');
  check('deposit data length', encodeDeposit(1n).length === 16);
  const pqIx = encodeWithdrawPq(0n, WITHDRAW_LAMPORTS, signed.next_key, signed.signature);
  check('withdraw_pq data length', pqIx.length === 8 + 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN,
    String(pqIx.length));
  check('withdraw_ed25519 data length', encodeWithdrawEd25519(1n).length === 16);
  const lockIx = encodeLockdown(0n, lockdown.next_key, lockdown.signature);
  check('lockdown data length', lockIx.length === 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN);
  check('the compute-budget instruction is the documented encoding',
    hex(encodeComputeUnitLimit(60_000)) === '0260ea0000');

  // Size is the constraint the account lists were designed around, so measure
  // the worst case: a destination that is not the fee payer, and so does not
  // collapse into the same account key. Each extra key costs 33 bytes.
  const payer = process.env.VERIFY_FEE_PAYER ?? FEED;
  const elsewhere = payer === FEED ? SYSTEM_PROGRAM : FEED;
  const blockhash = '11111111111111111111111111111111';
  const sizes: Record<string, number> = {};
  for (const [name, ixs] of [
    ['withdraw_pq', [
      await instruction(COMPUTE_BUDGET(), [], encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT)),
      await instruction(PROGRAM_ID, [
        { address: vaultAddress, signer: false, writable: true },
        { address: elsewhere, signer: false, writable: true },
      ], pqIx),
    ]],
    ['lockdown', [
      await instruction(COMPUTE_BUDGET(), [], encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT)),
      await instruction(PROGRAM_ID, [
        { address: vaultAddress, signer: false, writable: true },
      ], lockIx),
    ]],
    ['open_vault', [
      await instruction(PROGRAM_ID, [
        { address: payer, signer: true, writable: true },
        { address: vaultAddress, signer: false, writable: true },
        { address: FEED, signer: false, writable: false },
        { address: SYSTEM_PROGRAM, signer: false, writable: false },
      ], open),
    ]],
  ] as const) {
    const { size } = await buildTransaction([...ixs], payer, blockhash);
    sizes[name] = size;
    check(`${name} fits in a packet`, size <= MAX_TX_BYTES, `${size} B`);
  }
  // Byte-for-byte parity with the Rust client. These are the sizes
  // `docs/measurements.md` recorded from real devnet transactions sent by
  // `services/oracle-publisher`, so an exact match means the two clients build
  // the same wire format and not merely two things that happen to fit.
  check('withdraw_pq is the size the Rust client sends', sizes.withdraw_pq === 1190,
    `${sizes.withdraw_pq} B, measured 1190 B`);
  check('lockdown is the size the Rust client sends', sizes.lockdown === 1149,
    `${sizes.lockdown} B, measured 1149 B`);
  console.log(
    `  sizes: ${Object.entries(sizes).map(([k, v]) => `${k} ${v} B`).join(', ')} of ${MAX_TX_BYTES}`,
  );
}

function COMPUTE_BUDGET(): string {
  return 'ComputeBudget111111111111111111111111111111';
}

// ---------------------------------------------------------------------------
// devnet
// ---------------------------------------------------------------------------
const feePayer = process.env.VERIFY_FEE_PAYER;
if (!feePayer) {
  console.log(
    '\nnote: VERIFY_FEE_PAYER is unset, so the devnet simulations are skipped.\n' +
      '      Everything above is offline and complete.\n',
  );
} else {
  console.log('\ndevnet, by simulation');
  const account = await getAccount(vaultAddress);
  if (!account) {
    console.log(
      `  the test vault does not exist yet. Open it once with:\n\n` +
        `    cd .. && VAULT_WOTS_SEED_HEX=<the seed printed below> \\\n` +
        `      cargo run --manifest-path services/oracle-publisher/Cargo.toml -- \\\n` +
        `      vault open ${LABEL} ${FEED} ${feePayer} 100\n\n` +
        `    seed: ${seed}\n    vault: ${vaultAddress}\n`,
    );
    check('the test vault exists on devnet', false, vaultAddress);
  } else {
    check('the vault account is owned by the program', account.owner === PROGRAM_ID);
    check(`the vault account is ${VAULT_ACCOUNT_LEN} bytes`,
      account.data.length === VAULT_ACCOUNT_LEN, String(account.data.length));

    const vault = decodeVault(account.data);
    check('it decodes with the Vault discriminator', vault.seq >= 0n);
    check('the feed is the one in the address', vault.feed === FEED);
    check('the daily limit is the one in the address',
      vault.dailyLimitUsdE6 === DAILY_LIMIT_USD_E6);
    check('the remaining allowance never exceeds the limit',
      remainingUsdE6(vault, Math.floor(Date.now() / 1000)) <= vault.dailyLimitUsdE6);

    // T6, the rule that protects the one-time keys: the key this seed derives
    // for the vault's position must be the key the vault holds. If it is not,
    // signing would spend a key the chain will reject and burn the position.
    const derived = pq.vault_key_at(seed, domain, vault.seq.toString());
    check(`the derived key matches the vault at seq ${vault.seq}`,
      derived === vault.currentKey,
      `derived ${derived.slice(0, 12)}… vs chain ${vault.currentKey.slice(0, 12)}…`);

    // What the recover flow promises: the policy is part of the address, so
    // recovering with the wrong cap points at an address where nothing exists.
    // It cannot land on a different real vault, because the first key is in the
    // hash too and nobody else's vault was derived from this phrase.
    {
      const wrongPolicy = pq.vault_seed_hash(key0, ownerHex, feedHex, '1');
      const elsewhere = await vaultAddressFromSeedHash(wrongPolicy);
      check('recovering with the wrong policy finds no vault, not another one',
        elsewhere.address !== vaultAddress && (await getAccount(elsewhere.address)) === null,
        elsewhere.address);
    }

    const pricingFeed = await readFeed(vault.feed);
    check('the pricing feed reads from devnet', pricingFeed !== null, vault.feed);

    const vaultHex = await addressToHex(vaultAddress);
    const programHex = await addressToHex(PROGRAM_ID);

    // The T6 guard, which is the one that protects the one-time keys: a phrase
    // that does not control this position must be refused *before* signing.
    // Signing anyway would spend a position the chain rejects and publish the
    // real key for it.
    {
      const otherSeed = pq.recovery_phrase_to_seed(pq.generate_recovery_phrase());
      let refused = '';
      try {
        signPqAction(pq, otherSeed, domain, programHex, vaultHex, vault, {
          kind: 'withdraw',
          lamports: WITHDRAW_LAMPORTS,
          destinationHex: await addressToHex(feePayer),
        });
      } catch (err) {
        refused = err instanceof Error ? err.message : String(err);
      }
      check('a phrase that does not control the vault is refused before signing',
        /does not control the vault/.test(refused), refused.slice(0, 80));
      check('and the refusal names the position', refused.includes(`position ${vault.seq}`));
    }

    const signed = signPqAction(pq, seed, domain, programHex, vaultHex, vault, {
      kind: 'withdraw',
      lamports: WITHDRAW_LAMPORTS,
      destinationHex: await addressToHex(feePayer),
    });
    check('the page signs at the vault position with the vault key',
      signed.verifying_key === vault.currentKey);

    const blockhash = await latestBlockhash();

    // The honest path: the program must accept this.
    {
      const prepared = await prepareWithdrawPq(
        PROGRAM_ID, vaultAddress, feePayer, WITHDRAW_LAMPORTS,
        vault, signed, feePayer, blockhash,
      );
      // 32 bytes under the 1,190 measured above, because here the destination
      // *is* the fee payer — a user withdrawing to their own wallet — and the
      // two collapse into one account key. The worst case is asserted offline.
      check('withdrawing to the fee payer saves exactly one account key',
        prepared.size === 1190 - 32, `${prepared.size} B`);
      const result = await simulatePrepared(prepared);
      const code = errorCode(result);
      if (code === PROGRAM_ERROR.MathOverflow || code === PROGRAM_ERROR.RentFloor) {
        check('the test vault holds enough to withdraw from', false,
          `the vault is empty; deposit into ${vaultAddress} and re-run`);
      }
      check('the program accepts a browser-signed PQ withdrawal',
        result.err === null, JSON.stringify(result.err));
      check('and reports a compute cost under the requested limit',
        (result.unitsConsumed ?? 0) > 0 && (result.unitsConsumed ?? 0) < COMPUTE_UNIT_LIMIT,
        `${result.unitsConsumed} CU`);
      console.log(`  withdraw_pq simulated at ${result.unitsConsumed} CU`);
    }

    // The dishonest path. Changing the amount after signing must be refused —
    // the amount is covered by the signature, so this is the whole binding.
    {
      const result = await simulate([
        await instruction(COMPUTE_BUDGET(), [], encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT)),
        await instruction(PROGRAM_ID, [
          { address: vaultAddress, signer: false, writable: true },
          { address: feePayer, signer: false, writable: true },
        ], encodeWithdrawPq(vault.seq, WITHDRAW_LAMPORTS * 2n, signed.next_key, signed.signature)),
      ], feePayer, blockhash);
      check('raising the amount after signing is refused with InvalidSignature',
        errorCode(result) === PROGRAM_ERROR.InvalidSignature,
        `error ${errorCode(result)}, wanted ${PROGRAM_ERROR.InvalidSignature}`);
    }

    // Redirecting the funds must be refused too: the destination is part of the
    // digest, so a relayer swapping its own address in produces a digest the
    // signature does not cover.
    {
      const result = await simulate([
        await instruction(COMPUTE_BUDGET(), [], encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT)),
        await instruction(PROGRAM_ID, [
          { address: vaultAddress, signer: false, writable: true },
          { address: FEED, signer: false, writable: true },
        ], encodeWithdrawPq(vault.seq, WITHDRAW_LAMPORTS, signed.next_key, signed.signature)),
      ], feePayer, blockhash);
      check('redirecting the destination after signing is refused with InvalidSignature',
        errorCode(result) === PROGRAM_ERROR.InvalidSignature,
        `error ${errorCode(result)}, wanted ${PROGRAM_ERROR.InvalidSignature}`);
    }

    // Signing at the wrong key position must be refused. Done upward, at
    // seq + 1, so the test runs on a vault at seq 0 too — the defence is the
    // same `seq == vault.seq` check either way, and a position the vault has
    // already passed cannot be signed again anyway: that key is spent.
    {
      const wrong = vault.seq + 1n;
      const ahead = JSON.parse(
        pq.sign_withdraw_sol_json(
          seed, domain, programHex, vaultHex, wrong.toString(),
          WITHDRAW_LAMPORTS.toString(), await addressToHex(feePayer),
        ),
      ) as Signed;
      const result = await simulate([
        await instruction(COMPUTE_BUDGET(), [], encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT)),
        await instruction(PROGRAM_ID, [
          { address: vaultAddress, signer: false, writable: true },
          { address: feePayer, signer: false, writable: true },
        ], encodeWithdrawPq(wrong, WITHDRAW_LAMPORTS, ahead.next_key, ahead.signature)),
      ], feePayer, blockhash);
      check('a signature at the wrong key position is refused with InvalidSeq',
        errorCode(result) === PROGRAM_ERROR.InvalidSeq,
        `error ${errorCode(result)}, wanted ${PROGRAM_ERROR.InvalidSeq}`);
    }

    // Lockdown is simulated, never sent: it is one-way, and the test vault has
    // to stay Hybrid for the next run.
    {
      const lock = signPqAction(pq, seed, domain, programHex, vaultHex, vault, {
        kind: 'lockdown',
      });
      const result = await simulatePrepared(
        await prepareLockdown(PROGRAM_ID, vaultAddress, vault, lock, feePayer, blockhash),
      );
      check('the program accepts a browser-signed lockdown',
        result.err === null, JSON.stringify(result.err));
    }

    // deposit, which needs no signature of ours.
    {
      const result = await simulatePrepared(
        await prepareDeposit(PROGRAM_ID, vaultAddress, WITHDRAW_LAMPORTS, feePayer, blockhash),
      );
      check('the program accepts a deposit', result.err === null, JSON.stringify(result.err));
    }

    // withdraw_ed25519 reaches the staleness check. With the publisher stopped
    // the feed is stale and the program refuses — which still proves the
    // instruction decoded and the oracle gate is live. A decode failure would
    // look different, so both outcomes are reported rather than either passed.
    {
      const result = await simulatePrepared(
        await prepareWithdrawEd25519(
          PROGRAM_ID, vault, vaultAddress, WITHDRAW_LAMPORTS, feePayer, blockhash,
        ),
      );
      const logs = (result.logs ?? []).join('\n');
      check('withdraw_ed25519 reaches the program',
        /Instruction: WithdrawEd25519/.test(logs), logs.slice(-200));

      if (errorCode(result) === PROGRAM_ERROR.StalePrice) {
        // Correct behaviour, and the branch the design is proudest of: the cap
        // is only as good as the price behind it, so the hot path closes when
        // the oracle stops while the PQ path above keeps working. But it means
        // the cap itself cannot be tested, so say so instead of passing.
        console.log(
          '  the hot path is closed: the feed is stale, so the cap tests below\n' +
            '  cannot run. Publish once and re-run:\n' +
            '    cargo run --manifest-path services/oracle-publisher/Cargo.toml -- run --once',
        );
        check('a stale feed closes the hot path, as designed', true);
      } else {
        check('a fresh feed lets the capped path through', result.err === null,
          JSON.stringify(result.err));

        // The cap is the vault's entire claim, so test it refusing. The
        // program checks the allowance *before* the rent floor, so an amount
        // the vault does not even hold still exercises the cap and not the
        // balance.
        const overCap = 5_000_000_000n; // 5 SOL, far past $100/day
        const predicted = BigInt(
          pq.usd_e6_for_lamports(
            overCap.toString(),
            (pricingFeed?.price ?? 0n).toString(),
            pricingFeed?.expo ?? 0,
          ),
        );
        check('the page predicts this is over the allowance',
          predicted > remainingUsdE6(vault, Math.floor(Date.now() / 1000)),
          `${formatUsdE6(predicted)} vs ${formatUsdE6(remainingUsdE6(vault, Math.floor(Date.now() / 1000)))} left`);

        const refused = await simulatePrepared(
          await prepareWithdrawEd25519(
            PROGRAM_ID, vault, vaultAddress, overCap, feePayer, blockhash,
          ),
        );
        check('and the program refuses it with DailyLimitExceeded',
          errorCode(refused) === PROGRAM_ERROR.DailyLimitExceeded,
          `error ${errorCode(refused)}, wanted ${PROGRAM_ERROR.DailyLimitExceeded}`);
        console.log(
          `  the cap holds: ${formatUsdE6(predicted)} of SOL refused against a ` +
            `${formatUsdE6(vault.dailyLimitUsdE6)} daily allowance`,
        );
      }
    }
  }
}

async function latestBlockhash(): Promise<string> {
  const res = await rpc<{ value: { blockhash: string } }>('getLatestBlockhash', [
    { commitment: 'confirmed' },
  ]);
  return res.value.blockhash;
}

type SimResult = {
  err: unknown;
  logs: string[] | null;
  unitsConsumed?: number;
};


/** Simulate a transaction the page prepared, unsigned. */
async function simulatePrepared(prepared: {
  transaction: { serialize: (o: object) => Uint8Array };
  size: number;
}): Promise<SimResult> {
  const wire = prepared.transaction.serialize({
    requireAllSignatures: false,
    verifySignatures: false,
  });
  return simulateWire(wire);
}

/** Simulate without signing. `sigVerify: false` is what makes that legal. */
async function simulate(
  instructions: Awaited<ReturnType<typeof instruction>>[],
  payer: string,
  blockhash: string,
): Promise<SimResult> {
  const { transaction } = await buildTransaction(instructions, payer, blockhash);
  return simulateWire(
    transaction.serialize({ requireAllSignatures: false, verifySignatures: false }),
  );
}

async function simulateWire(wire: Uint8Array): Promise<SimResult> {
  const res = await rpc<{ value: SimResult }>('simulateTransaction', [
    Buffer.from(wire).toString('base64'),
    {
      encoding: 'base64',
      sigVerify: false,
      replaceRecentBlockhash: true,
      commitment: 'confirmed',
    },
  ]);
  return res.value;
}

async function rpc<T>(method: string, params: unknown[]): Promise<T> {
  const res = await fetch(RPC_URL, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  const body = (await res.json()) as { result?: T; error?: { message: string } };
  if (body.error) throw new Error(`RPC ${method}: ${body.error.message}`);
  if (body.result === undefined) throw new Error(`RPC ${method}: no result`);
  return body.result;
}

console.log(`\n${pass} passed, ${fail} failed`);
process.exit(fail === 0 ? 0 : 1);
