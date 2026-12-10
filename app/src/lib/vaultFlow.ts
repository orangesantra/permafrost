/**
 * The vault's five actions, as one function each.
 *
 * Kept out of the page for the reason `lib/exposure.ts` is: a verification
 * script can call these, and a check that re-derives what it is checking
 * proves nothing. Each one returns the transaction's wire bytes plus what the
 * UI needs to say about it, and signs nothing itself — the wallet signs, and
 * `sendAndConfirm` submits.
 */
import type { PqWasm, SignedVaultAction } from './pq';
import {
  addressToHex,
  buildTransaction,
  COMPUTE_UNIT_LIMIT,
  encodeComputeUnitLimit,
  encodeDeposit,
  encodeLockdown,
  encodeOpenVault,
  encodeWithdrawEd25519,
  encodeWithdrawPq,
  instruction,
  SYSTEM_PROGRAM,
  type Vault,
  vaultAddressFromSeedHash,
} from './program';
import { unhex } from './hex';

const COMPUTE_BUDGET_PROGRAM = 'ComputeBudget111111111111111111111111111111';

export type Prepared = {
  /** Ready for the wallet, which fills the one signature slot. */
  transaction: Awaited<ReturnType<typeof buildTransaction>>['transaction'];
  size: number;
};

export type VaultPolicy = {
  /** KDF label. One vault per label per recovery phrase. */
  label: string;
  feed: string;
  /** The Ed25519 hot key, or the system program for a PQ-only vault. */
  owner: string;
  dailyLimitUsdE6: bigint;
};

/**
 * Where a vault will live, before it exists.
 *
 * Every policy field is inside the address, so this is also the check that the
 * settings on screen are the settings the vault will have.
 */
export async function deriveVault(
  pq: PqWasm,
  seedHex: string,
  policy: VaultPolicy,
): Promise<{ address: string; key0: string; domain: string }> {
  const domain = pq.vault_domain(policy.label);
  const key0 = pq.vault_key_at(seedHex, domain, '0');
  const seedHash = pq.vault_seed_hash(
    key0,
    await addressToHex(policy.owner),
    await addressToHex(policy.feed),
    policy.dailyLimitUsdE6.toString(),
  );
  const { address } = await vaultAddressFromSeedHash(seedHash);
  return { address, key0, domain };
}

export async function prepareOpenVault(
  programId: string,
  address: string,
  key0: string,
  policy: VaultPolicy,
  payer: string,
  blockhash: string,
): Promise<Prepared> {
  const ix = await instruction(
    programId,
    [
      { address: payer, signer: true, writable: true },
      { address, signer: false, writable: true },
      { address: policy.feed, signer: false, writable: false },
      { address: SYSTEM_PROGRAM, signer: false, writable: false },
    ],
    encodeOpenVault(
      key0,
      unhex(await addressToHex(policy.owner)),
      policy.dailyLimitUsdE6,
    ),
  );
  return buildTransaction([ix], payer, blockhash);
}

export async function prepareDeposit(
  programId: string,
  address: string,
  lamports: bigint,
  depositor: string,
  blockhash: string,
): Promise<Prepared> {
  const ix = await instruction(
    programId,
    [
      { address: depositor, signer: true, writable: true },
      { address, signer: false, writable: true },
      { address: SYSTEM_PROGRAM, signer: false, writable: false },
    ],
    encodeDeposit(lamports),
  );
  return buildTransaction([ix], depositor, blockhash);
}

/**
 * The hot path. The program requires the destination to *be* the owner, so a
 * stolen key cannot sweep elsewhere — the owner can forward it afterwards.
 */
export async function prepareWithdrawEd25519(
  programId: string,
  vault: Vault,
  address: string,
  lamports: bigint,
  owner: string,
  blockhash: string,
): Promise<Prepared> {
  const ix = await instruction(
    programId,
    [
      { address: owner, signer: true, writable: false },
      { address, signer: false, writable: true },
      { address: vault.feed, signer: false, writable: false },
      { address: owner, signer: false, writable: true },
    ],
    encodeWithdrawEd25519(lamports),
  );
  return buildTransaction([ix], owner, blockhash);
}

/**
 * Sign a PQ action with the recovery seed, refusing if the key does not match.
 *
 * This is the rule that protects the one-time keys. The on-chain `seq` *is* the
 * key position, and a Winternitz key may be used once: if the key this seed
 * derives for the vault's position is not the key the vault holds, signing
 * would spend a position the chain rejects — the signature is wasted and the
 * real key for that position is now public. So the mismatch is refused here,
 * before any signing happens, rather than discovered as a failed transaction.
 */
export function signPqAction(
  pq: PqWasm,
  seedHex: string,
  domain: string,
  programId: string,
  vaultAddressHex: string,
  vault: Vault,
  action: { kind: 'withdraw'; lamports: bigint; destinationHex: string } | { kind: 'lockdown' },
): SignedVaultAction {
  const derived = pq.vault_key_at(seedHex, domain, vault.seq.toString());
  if (derived !== vault.currentKey) {
    throw new Error(
      `This recovery phrase does not control the vault at position ${vault.seq}. ` +
        `It derives ${derived.slice(0, 12)}… where the vault holds ` +
        `${vault.currentKey.slice(0, 12)}…. Nothing was signed.`,
    );
  }
  const json =
    action.kind === 'withdraw'
      ? pq.sign_withdraw_sol_json(
          seedHex,
          domain,
          programId,
          vaultAddressHex,
          vault.seq.toString(),
          action.lamports.toString(),
          action.destinationHex,
        )
      : pq.sign_lockdown_json(
          seedHex,
          domain,
          programId,
          vaultAddressHex,
          vault.seq.toString(),
        );
  return JSON.parse(json) as SignedVaultAction;
}

export async function prepareWithdrawPq(
  programId: string,
  address: string,
  destination: string,
  lamports: bigint,
  vault: Vault,
  signed: SignedVaultAction,
  payer: string,
  blockhash: string,
): Promise<Prepared> {
  const instructions = [
    await instruction(
      COMPUTE_BUDGET_PROGRAM,
      [],
      encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT),
    ),
    await instruction(
      programId,
      [
        { address, signer: false, writable: true },
        { address: destination, signer: false, writable: true },
      ],
      encodeWithdrawPq(vault.seq, lamports, signed.next_key, signed.signature),
    ),
  ];
  return buildTransaction(instructions, payer, blockhash);
}

export async function prepareLockdown(
  programId: string,
  address: string,
  vault: Vault,
  signed: SignedVaultAction,
  payer: string,
  blockhash: string,
): Promise<Prepared> {
  const instructions = [
    await instruction(
      COMPUTE_BUDGET_PROGRAM,
      [],
      encodeComputeUnitLimit(COMPUTE_UNIT_LIMIT),
    ),
    await instruction(
      programId,
      [{ address, signer: false, writable: true }],
      encodeLockdown(vault.seq, signed.next_key, signed.signature),
    ),
  ];
  return buildTransaction(instructions, payer, blockhash);
}
