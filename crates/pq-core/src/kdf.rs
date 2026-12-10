//! Deterministic derivation of Winternitz key material from a master seed.
//!
//! # The rule this module exists to enforce
//!
//! A Winternitz key signs exactly one message. Two signatures from one key let
//! anyone forge a third. The safeguard is that **the key position is decided by
//! on-chain state, not by the signer**: the key for position `seq` is
//! `derive(seed, feed_id, seq)`, so there is no local counter that can drift out
//! of step with the chain after a crash, a restart, or a rollback.
//!
//! `solana-winternitz`'s `hazmat` keys record no usage state — the crate is
//! explicit that this is the caller's job. So the discipline in
//! `docs/threat-model.md` (T1-T6) is mandatory, not defence in depth.
//!
//! # Why the salt is derived rather than sampled
//!
//! `sign_at` samples a random salt until one meets the scheme's target sum. That
//! makes a signature unreproducible: if the process dies after signing but
//! before the transaction is confirmed, the signature is gone, and re-signing
//! the same position with a *fresh* salt produces a second distinct signature
//! from a one-time key — exactly the fatal case.
//!
//! Deriving the salt from `(seed, feed_id, seq, digest, trial)` makes signing a
//! pure function. Re-running it after a crash reproduces byte-identical output,
//! so a retry is a rebroadcast rather than a second signature.
//!
//! This does **not** make it safe to sign a *different* message at a spent
//! position: a different digest yields a different signature from the same key,
//! which is the forgeable case. Only `seq` discipline prevents that.

use solana_winternitz::{
    primitives::{ELEMENTS_LEN, SALT_LEN},
    PARAMETER_LEN,
};

use crate::DIGEST_LEN;

/// Chain starts for one leaf, as `hazmat` expects them (828 bytes).
pub const WOTS_SECRETS_LEN: usize = ELEMENTS_LEN;
/// The public parameter `P` (18 bytes).
pub const WOTS_PARAMETER_LEN: usize = PARAMETER_LEN;
/// Total derived bytes per position (846).
pub const WOTS_MATERIAL_LEN: usize = WOTS_SECRETS_LEN + WOTS_PARAMETER_LEN;
/// Salt length carried in a signature (21 bytes).
pub const WOTS_SALT_LEN: usize = SALT_LEN;

/// Master-seed length.
pub const SEED_LEN: usize = 32;

/// Domain tag separating key-material derivation from every other hash use.
pub const DOMAIN_WOTS_KDF: &[u8] = b"PERMAFROST:WOTS-KDF:v1";
/// Domain tag separating salt derivation from key-material derivation.
pub const DOMAIN_WOTS_SALT: &[u8] = b"PERMAFROST:WOTS-SALT:v1";

const fn padded_tag(tag: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < tag.len() {
        out[i] = tag[i];
        i += 1;
    }
    out
}

/// Secret key material for one signing position. Wiped on drop.
///
/// Deliberately does not implement `Debug`, `Clone` or `Copy`: this must not be
/// duplicated into a log line or a second buffer by accident.
pub struct WotsMaterial {
    secrets: [u8; WOTS_SECRETS_LEN],
    parameter: [u8; WOTS_PARAMETER_LEN],
}

impl WotsMaterial {
    /// Chain starts, to hand to `hazmat::SecretKey::from_secrets`.
    pub fn secrets(&self) -> &[u8; WOTS_SECRETS_LEN] {
        &self.secrets
    }

    /// The public parameter `P`.
    pub fn parameter(&self) -> [u8; WOTS_PARAMETER_LEN] {
        self.parameter
    }
}

impl Drop for WotsMaterial {
    fn drop(&mut self) {
        wipe(&mut self.secrets);
        wipe(&mut self.parameter);
    }
}

/// Overwrite, then make the result observable so the stores are not elided.
///
/// `black_box` rather than `write_volatile` keeps this crate `forbid(unsafe_code)`.
/// It is a best-effort scrub: copies the optimiser made elsewhere may remain.
fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        *byte = 0;
    }
    let _ = core::hint::black_box(&bytes);
}

/// Expand a 32-byte block stream into `out`, counter mode over Keccak-256.
fn expand(tag: &[u8; 32], inputs: &[&[u8]], out: &mut [u8]) {
    let mut counter: u32 = 0;
    let mut written = 0usize;
    while written < out.len() {
        let ctr = counter.to_le_bytes();
        // tag ‖ inputs... ‖ counter
        let mut parts: [&[u8]; 8] = [&[]; 8];
        let mut n = 0;
        parts[n] = tag;
        n += 1;
        for i in inputs {
            parts[n] = i;
            n += 1;
        }
        parts[n] = &ctr;
        n += 1;
        let block = solana_keccak_hasher::hashv(&parts[..n]).to_bytes();
        let take = core::cmp::min(32, out.len() - written);
        out[written..written + take].copy_from_slice(&block[..take]);
        written += take;
        counter += 1;
    }
}

/// Derive the key material for one `(feed, position)` pair.
///
/// Distinct `feed_id` or `seq` values give independent chain starts, which the
/// signature crate requires: chain starts must never be reused across keys.
/// Domain tag for turning recovery-phrase entropy into a WOTS seed.
pub const DOMAIN_RECOVERY_SEED: &[u8] = b"PERMAFROST:RECOVERY-SEED:v1";

/// Length of the entropy a 24-word recovery phrase encodes.
pub const RECOVERY_ENTROPY_LEN: usize = 32;

/// Turn recovery-phrase entropy into the seed every vault key derives from.
///
/// Lives here, beside [`derive_wots_material`], because it is the first link in
/// the same chain: the browser creates a vault from a phrase and the CLI must
/// reach the identical keys from the identical words, or the vault is
/// unspendable. A phrase is encoded with BIP-39 (its wordlist and its
/// checksum), but the seed is **not** BIP-39's PBKDF2-SHA512 output — it is
/// Keccak over the raw entropy, so the project keeps one hash family and the
/// phrase cannot be mistaken for a working wallet seed. See
/// `docs/decisions.md` D19.
pub fn seed_from_recovery_entropy(entropy: &[u8; RECOVERY_ENTROPY_LEN]) -> [u8; SEED_LEN] {
    solana_keccak_hasher::hashv(&[DOMAIN_RECOVERY_SEED, entropy]).to_bytes()
}

pub fn derive_wots_material(seed: &[u8; SEED_LEN], feed_id: &[u8; 32], seq: u64) -> WotsMaterial {
    let tag = padded_tag(DOMAIN_WOTS_KDF);
    let seq_le = seq.to_le_bytes();
    let mut buf = [0u8; WOTS_MATERIAL_LEN];
    expand(&tag, &[seed, feed_id, &seq_le], &mut buf);

    let mut secrets = [0u8; WOTS_SECRETS_LEN];
    secrets.copy_from_slice(&buf[..WOTS_SECRETS_LEN]);
    let mut parameter = [0u8; WOTS_PARAMETER_LEN];
    parameter.copy_from_slice(&buf[WOTS_SECRETS_LEN..]);
    wipe(&mut buf);

    WotsMaterial { secrets, parameter }
}

/// Derive salt candidate `trial` for signing `digest` at `(feed_id, seq)`.
///
/// The caller increments `trial` until the scheme accepts a salt, then records
/// which one worked. Re-running with the same inputs reproduces the same
/// signature, so a retry after a crash rebroadcasts rather than re-signs.
pub fn derive_salt(
    seed: &[u8; SEED_LEN],
    feed_id: &[u8; 32],
    seq: u64,
    digest: &[u8; DIGEST_LEN],
    trial: u32,
) -> [u8; WOTS_SALT_LEN] {
    let tag = padded_tag(DOMAIN_WOTS_SALT);
    let seq_le = seq.to_le_bytes();
    let trial_le = trial.to_le_bytes();
    let mut out = [0u8; WOTS_SALT_LEN];
    expand(&tag, &[seed, feed_id, &seq_le, digest, &trial_le], &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; SEED_LEN] = [0x11; SEED_LEN];
    const FEED_A: [u8; 32] = [0xAA; 32];
    const FEED_B: [u8; 32] = [0xBB; 32];
    const DIGEST: [u8; DIGEST_LEN] = [0x42; DIGEST_LEN];

    fn material_bytes(seed: &[u8; SEED_LEN], feed: &[u8; 32], seq: u64) -> [u8; WOTS_MATERIAL_LEN] {
        let m = derive_wots_material(seed, feed, seq);
        let mut out = [0u8; WOTS_MATERIAL_LEN];
        out[..WOTS_SECRETS_LEN].copy_from_slice(m.secrets());
        out[WOTS_SECRETS_LEN..].copy_from_slice(&m.parameter());
        out
    }

    #[test]
    fn k1_derivation_is_deterministic() {
        // The publisher must be able to rebuild a position's key after a restart.
        assert_eq!(
            material_bytes(&SEED, &FEED_A, 7),
            material_bytes(&SEED, &FEED_A, 7)
        );
    }

    #[test]
    fn k2_each_position_gets_independent_material() {
        // The signature crate requires that chain starts are never reused
        // across keys, so consecutive positions must not overlap at all.
        let a = material_bytes(&SEED, &FEED_A, 0);
        let b = material_bytes(&SEED, &FEED_A, 1);
        assert_ne!(a, b);
        // Not merely different: no 32-byte block should coincide.
        for (i, (x, y)) in a.chunks(32).zip(b.chunks(32)).enumerate() {
            assert_ne!(x, y, "block {i} repeated across positions");
        }
    }

    #[test]
    fn k3_feeds_are_domain_separated() {
        // One seed serves many feeds, so the same position on two feeds must
        // still produce independent keys.
        assert_ne!(
            material_bytes(&SEED, &FEED_A, 0),
            material_bytes(&SEED, &FEED_B, 0)
        );
    }

    #[test]
    fn k4_a_different_seed_gives_different_material() {
        let other = [0x22; SEED_LEN];
        assert_ne!(
            material_bytes(&SEED, &FEED_A, 0),
            material_bytes(&other, &FEED_A, 0)
        );
    }

    #[test]
    fn k5_salt_is_reproducible_and_varies_by_trial() {
        let t0 = derive_salt(&SEED, &FEED_A, 3, &DIGEST, 0);
        assert_eq!(t0, derive_salt(&SEED, &FEED_A, 3, &DIGEST, 0));
        assert_ne!(t0, derive_salt(&SEED, &FEED_A, 3, &DIGEST, 1));
    }

    #[test]
    fn k6_salt_is_bound_to_the_message_and_position() {
        let base = derive_salt(&SEED, &FEED_A, 3, &DIGEST, 0);
        let other_digest = derive_salt(&SEED, &FEED_A, 3, &[0x43; DIGEST_LEN], 0);
        let other_seq = derive_salt(&SEED, &FEED_A, 4, &DIGEST, 0);
        assert_ne!(base, other_digest);
        assert_ne!(base, other_seq);
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn k9_recovery_seed_is_domain_separated_and_stable() {
        let entropy = [7u8; RECOVERY_ENTROPY_LEN];
        let seed = seed_from_recovery_entropy(&entropy);
        // Frozen: a change here makes every existing phrase derive different
        // keys, which would strand funds in vaults created before it.
        assert_eq!(
            seed,
            solana_keccak_hasher::hashv(&[DOMAIN_RECOVERY_SEED, &entropy]).to_bytes()
        );
        // Not the bare hash of the entropy: the domain tag must be covered.
        assert_ne!(seed, solana_keccak_hasher::hash(&entropy).to_bytes());
        // One bit of entropy changes the whole seed.
        let mut other = entropy;
        other[31] ^= 1;
        assert_ne!(seed, seed_from_recovery_entropy(&other));
    }
}
