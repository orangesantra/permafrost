/**
 * Loads `pq-wasm` in the browser.
 *
 * Client-side only: it is signing code, and it needs `crypto.getRandomValues`
 * for a recovery phrase. `public/pq/` is produced by `npm run wasm`, which also
 * runs the gate that requires the wasm output to be byte-identical to native
 * Rust — the browser and the publisher must agree on every signed byte.
 */
let loading: Promise<PqWasm> | null = null;

export type SignedVaultAction = {
  verifying_key: string;
  next_key: string;
  digest: string;
  signature: string;
  trial: number;
  message: string;
};

export type PqWasm = {
  generate_recovery_phrase: () => string;
  recovery_phrase_to_seed: (phrase: string) => string;
  vault_domain: (label: string) => string;
  vault_key_at: (seed: string, domain: string, seq: string) => string;
  vault_seed_hash: (
    key0: string,
    owner: string,
    feed: string,
    dailyLimitUsdE6: string,
  ) => string;
  vault_seed_prefix: () => string;
  sign_withdraw_sol_json: (
    seed: string,
    domain: string,
    programId: string,
    vault: string,
    seq: string,
    amount: string,
    destination: string,
  ) => string;
  sign_lockdown_json: (
    seed: string,
    domain: string,
    programId: string,
    vault: string,
    seq: string,
  ) => string;
  wots_verify: (key: string, digest: string, signature: string) => boolean;
  keccak256: (dataHex: string) => string;
  /** What a lamport amount costs against the hot key's cap, USD x 1e6. */
  usd_e6_for_lamports: (lamports: string, price: string, expo: number) => string;
  build_info: () => string;
};

export function loadPq(): Promise<PqWasm> {
  if (typeof window === 'undefined') {
    return Promise.reject(
      new Error('pq-wasm is client-side only; load it from a client component'),
    );
  }
  // One instance per page load. Re-initialising would be wasted work, and the
  // module holds no state worth resetting.
  loading ??= (async () => {
    const mod = (await import(
      /* webpackIgnore: true */ '/pq/pq_wasm.js' as string
    )) as { default: (input: { module_or_path: string }) => Promise<unknown> } & PqWasm;
    await mod.default({ module_or_path: '/pq/pq_wasm_bg.wasm' });
    return mod as unknown as PqWasm;
  })().catch((error) => {
    // Clear the cache so a transient failure can be retried rather than
    // leaving every later call rejecting with the same stale error.
    loading = null;
    throw new Error(
      `could not load pq-wasm from /pq/. Run \`npm run wasm\` in app/. (${String(error)})`,
    );
  });
  return loading;
}

export const parseSigned = (json: string): SignedVaultAction =>
  JSON.parse(json) as SignedVaultAction;
