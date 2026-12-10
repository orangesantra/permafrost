/**
 * The browser's wallet, through the provider it injects.
 *
 * No wallet-adapter dependency. The scanner needs an address; the vault will
 * need `signTransaction`, which the injected provider also has. A package to
 * reach two methods would buy a modal, not a capability — and this page's claim
 * is that it reads the chain directly, which is easier to believe with fewer
 * layers between the claim and the request.
 */

/**
 * A transaction the wallet can sign.
 *
 * Structurally typed rather than imported from `@solana/web3.js`, so this file
 * stays free of it: the provider only needs something with a signature slot it
 * can fill, and every wallet accepts the web3.js `Transaction` that
 * `program.ts` builds.
 */
export type Signable = {
  serialize(config?: {
    requireAllSignatures?: boolean;
    verifySignatures?: boolean;
  }): Uint8Array;
};

/** Anything with a `toString`, or the address already as a string. */
type KeyLike = string | { toString(): string };

/**
 * An injected provider.
 *
 * `connect` is typed as resolving to *possibly* nothing, because that is what
 * wallets actually do. Phantom resolves with `{ publicKey }`; Solflare and
 * others resolve with nothing and set `provider.publicKey` instead. Assuming
 * the first shape reads `undefined.toString()` on the second.
 */
type Injected = {
  isPhantom?: boolean;
  publicKey?: KeyLike | null;
  connect(options?: {
    onlyIfTrusted?: boolean;
  }): Promise<{ publicKey?: KeyLike | null } | void>;
  disconnect?(): Promise<void>;
  signTransaction?<T extends Signable>(transaction: T): Promise<T>;
};

declare global {
  interface Window {
    solana?: Injected;
    solflare?: Injected;
    backpack?: Injected;
  }
}

/** The first injected provider, or null when no wallet is installed. */
export function injectedWallet(): Injected | null {
  if (typeof window === 'undefined') return null;
  return window.solana ?? window.solflare ?? window.backpack ?? null;
}

/**
 * Connect, and get the address out of whichever place the wallet put it.
 *
 * Both sources are checked because neither is universal, and a wallet that
 * reports success without an address anywhere is a wallet this cannot use —
 * said plainly, rather than as a `TypeError` from reading `toString` of
 * `undefined`.
 */
async function addressFrom(
  provider: Injected,
  options?: { onlyIfTrusted?: boolean },
): Promise<string> {
  const result = await provider.connect(options);
  const key = (result && result.publicKey) ?? provider.publicKey;
  if (key === null || key === undefined) {
    throw new Error(
      'The wallet reported a successful connection but gave no address. ' +
        'Try unlocking it and connecting again, or paste an address instead.',
    );
  }
  const address = typeof key === 'string' ? key : key.toString();
  if (address.length < 32) {
    throw new Error(`The wallet returned ${address || 'an empty address'}.`);
  }
  return address;
}

/** Prompt for access. Throws if no wallet is installed or the user declines. */
export async function connectWallet(): Promise<string> {
  const provider = injectedWallet();
  if (!provider) {
    throw new Error(
      'No Solana wallet found in this browser. Paste an address instead.',
    );
  }
  return addressFrom(provider);
}

/**
 * The address of an already-trusted wallet, without prompting.
 *
 * Returns null when nothing is connected, which is the common case and not an
 * error — a wallet the user has not approved for this site must not be read.
 */
export async function reconnectWallet(): Promise<string | null> {
  const provider = injectedWallet();
  if (!provider) return null;
  try {
    return await addressFrom(provider, { onlyIfTrusted: true });
  } catch {
    return null;
  }
}

/**
 * Have the wallet sign, without sending.
 *
 * `signTransaction` rather than `signAndSendTransaction`: every wallet
 * implements it, and keeping the submission in `program.ts` means the
 * 1,232-byte assertion runs against the bytes that actually go to the network.
 */
export async function signTransaction<T extends Signable>(
  transaction: T,
): Promise<T> {
  const provider = injectedWallet();
  if (!provider?.signTransaction) {
    throw new Error('This wallet cannot sign transactions in the browser.');
  }
  return provider.signTransaction(transaction);
}
