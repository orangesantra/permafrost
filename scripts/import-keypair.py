#!/usr/bin/env python3
"""Convert a base58 Solana secret key into the 64-byte JSON keypair file format.

Wallets export a base58 string; the Solana CLI and the publisher expect a JSON
array of 64 bytes. This converts one to the other and prints only the public
address, never the secret.

    python3 scripts/import-keypair.py <base58-secret> keys/relayer.json

Read the secret from a file or env var rather than your shell history where you
can: anything typed on a command line lands in ~/.bash_history.

    python3 scripts/import-keypair.py "$(cat /tmp/secret)" keys/relayer.json
"""
import json
import os
import stat
import sys

ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58decode(s: str) -> bytes:
    n = 0
    for ch in s:
        try:
            n = n * 58 + ALPHABET.index(ch)
        except ValueError:
            raise SystemExit(f"not base58: {ch!r} is not in the alphabet")
    body = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return b"\x00" * (len(s) - len(s.lstrip("1"))) + body


def b58encode(b: bytes) -> str:
    n = int.from_bytes(b, "big")
    out = ""
    while n:
        n, rem = divmod(n, 58)
        out = ALPHABET[rem] + out
    return "1" * (len(b) - len(b.lstrip(b"\x00"))) + out


def main() -> None:
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    secret, dest = sys.argv[1], sys.argv[2]

    raw = b58decode(secret.strip())
    if len(raw) != 64:
        raise SystemExit(
            f"expected 64 bytes, got {len(raw)}. A 32-byte value is a seed, not a "
            "full keypair, and the public key cannot be recovered from it here."
        )

    os.makedirs(os.path.dirname(dest) or ".", exist_ok=True)
    with open(dest, "w") as fh:
        json.dump(list(raw), fh)
    os.chmod(dest, stat.S_IRUSR | stat.S_IWUSR)  # 0600

    print(f"wrote {dest} (mode 0600)")
    print(f"public address: {b58encode(raw[32:])}")
    print("\nVerify with:  solana address -k", dest)


if __name__ == "__main__":
    main()
