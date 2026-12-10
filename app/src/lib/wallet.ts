/**
 * The browser's wallet, through the provider it injects.
 *
 * No wallet-adapter dependency. The scanner needs an address; the vault will
 * need `signTransaction`, which the injected provider also has. A package to
 * reach two methods would buy a modal, not a capability — and this page's claim
 * is that it reads the chain directly, which is easier to believe with fewer
 * layers between the claim and the request.
 */

type Injected = {
  isPhantom?: boolean;
  publicKey?: { toString(): string } | null;
  connect(options?: {
    onlyIfTrusted?: boolean;
  }): Promise<{ publicKey: { toString(): string } }>;
  disconnect?(): Promise<void>;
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

/** Prompt for access. Throws if no wallet is installed or the user declines. */
export async function connectWallet(): Promise<string> {
  const provider = injectedWallet();
  if (!provider) {
    throw new Error(
      'No Solana wallet found in this browser. Paste an address instead.',
    );
  }
  const { publicKey } = await provider.connect();
  return publicKey.toString();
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
    const { publicKey } = await provider.connect({ onlyIfTrusted: true });
    return publicKey.toString();
  } catch {
    return null;
  }
}
