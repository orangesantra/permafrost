/**
 * Keeping a vault's recovery seed in the browser, under a password.
 *
 * The seed derives every Winternitz key the vault will ever use. Holding it in
 * `localStorage` in the clear would mean any script on this origin, and anyone
 * with the machine, owns the vault — so it is encrypted with a key derived from
 * a password the user types, and the plaintext exists only in a variable while
 * a signature is being produced.
 *
 * This is **not** a substitute for the 24 words. A cleared browser takes the
 * encrypted copy with it; the words are the only backup, which is why the
 * create flow will not proceed until they have been shown.
 *
 * ## On SHA-256
 *
 * Keccak is this project's hash everywhere a signature or a derivation depends
 * on it. WebCrypto's PBKDF2 offers only the SHA family, and a password KDF must
 * run in native code to be slow enough to matter. This is local encryption of a
 * file at rest, not a signed layout, so the exception is narrow and deliberate
 * — the same shape as BIP-39's own SHA-256 checksum in `pq-wasm`.
 */

const STORAGE_KEY = 'permafrost.vaults.v1';

/**
 * PBKDF2 rounds. OWASP's 2023 floor for PBKDF2-HMAC-SHA256 is 600,000, and
 * this runs once per unlock on a key that guards a vault.
 */
export const PBKDF2_ITERATIONS = 600_000;

export type StoredVault = {
  version: 1;
  /** The vault's address, which is also its identity in this list. */
  address: string;
  /** KDF label for the key chain. One vault per label per phrase. */
  label: string;
  feed: string;
  feedLabel: string;
  /** The Ed25519 hot key this vault was opened for. */
  owner: string;
  /** USD x 1e6, as a decimal string: `bigint` does not survive JSON. */
  dailyLimitUsdE6: string;
  createdAt: number;
  /** AES-GCM ciphertext over the 32-byte seed, base64. */
  cipher: string;
  iv: string;
  salt: string;
  iterations: number;
};

const toBase64 = (bytes: Uint8Array): string => {
  let out = '';
  for (const byte of bytes) out += String.fromCharCode(byte);
  return btoa(out);
};

// Typed as backed by an ArrayBuffer, not an ArrayBufferLike: WebCrypto's
// `BufferSource` excludes SharedArrayBuffer, and `Uint8Array.from` widens.
const fromBase64 = (text: string): Uint8Array<ArrayBuffer> => {
  const raw = atob(text);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return bytes;
};

async function deriveKey(
  password: string,
  salt: Uint8Array<ArrayBuffer>,
  iterations: number,
): Promise<CryptoKey> {
  const material = await crypto.subtle.importKey(
    'raw',
    new TextEncoder().encode(password),
    'PBKDF2',
    false,
    ['deriveKey'],
  );
  return crypto.subtle.deriveKey(
    { name: 'PBKDF2', salt, iterations, hash: 'SHA-256' },
    material,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  );
}

/** Encrypt a seed under a password. Returns the fields to store beside it. */
export async function sealSeed(
  seedHex: string,
  password: string,
): Promise<Pick<StoredVault, 'cipher' | 'iv' | 'salt' | 'iterations'>> {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const key = await deriveKey(password, salt, PBKDF2_ITERATIONS);
  const cipher = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv },
    key,
    new TextEncoder().encode(seedHex),
  );
  return {
    cipher: toBase64(new Uint8Array(cipher)),
    iv: toBase64(iv),
    salt: toBase64(salt),
    iterations: PBKDF2_ITERATIONS,
  };
}

/**
 * Decrypt a stored seed.
 *
 * A wrong password fails AES-GCM's authentication tag rather than returning
 * different bytes, so there is no path where a typo silently derives the wrong
 * key chain and signs at a position the vault will reject.
 */
export async function openSeed(
  stored: StoredVault,
  password: string,
): Promise<string> {
  const key = await deriveKey(
    password,
    fromBase64(stored.salt),
    stored.iterations,
  );
  let plain: ArrayBuffer;
  try {
    plain = await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: fromBase64(stored.iv) },
      key,
      fromBase64(stored.cipher),
    );
  } catch {
    throw new Error('Wrong password for this vault.');
  }
  const seedHex = new TextDecoder().decode(plain);
  if (!/^[0-9a-f]{64}$/.test(seedHex)) {
    throw new Error('The stored seed is not 32 bytes of hex; it may be corrupt.');
  }
  return seedHex;
}

/**
 * Every vault this browser knows about.
 *
 * Returns an empty list rather than throwing when storage is unavailable — a
 * private window or blocked site data is a normal condition, and the page must
 * still work with the 24 words typed in by hand.
 */
export function listVaults(): StoredVault[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (entry): entry is StoredVault =>
        typeof entry === 'object' &&
        entry !== null &&
        typeof (entry as StoredVault).address === 'string' &&
        typeof (entry as StoredVault).cipher === 'string',
    );
  } catch {
    return [];
  }
}

/** Add or replace a vault. Returns false when storage refused the write. */
export function saveVault(vault: StoredVault): boolean {
  try {
    const others = listVaults().filter((v) => v.address !== vault.address);
    localStorage.setItem(STORAGE_KEY, JSON.stringify([...others, vault]));
    return true;
  } catch {
    return false;
  }
}

/** Forget a vault locally. The vault itself is unaffected. */
export function forgetVault(address: string): void {
  try {
    const left = listVaults().filter((v) => v.address !== address);
    localStorage.setItem(STORAGE_KEY, JSON.stringify(left));
  } catch {
    /* nothing to forget if storage is unavailable */
  }
}
