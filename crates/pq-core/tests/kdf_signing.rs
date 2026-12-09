//! Proves the derived key material actually works with `solana-winternitz`,
//! and that signing a position is a reproducible pure function.
//!
//! These live in an integration test because signing needs the crate's
//! host-only `sign` feature, while `pq-core` itself is `no_std`.

use pq_core::{derive_salt, derive_wots_material, DIGEST_LEN, SEED_LEN, WOTS_KEY_LEN};
use solana_winternitz::{
    hazmat::{OneTime, SecretKey},
    Signature,
};

/// Matches `solana_winternitz::hazmat::MAX_TRIALS`.
const MAX_TRIALS: u32 = 4096;

const SEED: [u8; SEED_LEN] = [0x11; SEED_LEN];
const FEED: [u8; 32] = [0xAA; 32];

fn key_at(seq: u64) -> SecretKey {
    let m = derive_wots_material(&SEED, &FEED, seq);
    SecretKey::from_secrets(m.secrets(), m.parameter()).expect("derived material must be valid")
}

/// Sign deterministically: walk derived salt candidates until one is accepted.
fn sign_at(seq: u64, digest: &[u8; DIGEST_LEN]) -> (Signature, u32) {
    let sk = key_at(seq);
    for trial in 0..MAX_TRIALS {
        let salt = derive_salt(&SEED, &FEED, seq, digest, trial);
        if let Some(sig) = sk.sign_at_with_salt(0, digest, &salt) {
            return (sig, trial);
        }
    }
    panic!("no derived salt met the target sum in {MAX_TRIALS} trials");
}

#[test]
fn s1_derived_key_signs_and_verifies() {
    let digest = [0x42; DIGEST_LEN];
    let (sig, trial) = sign_at(0, &digest);
    key_at(0)
        .verifying_key()
        .verify(&digest, &sig)
        .expect("signature from derived material must verify");
    // Sanity: salt sampling should succeed quickly, not near the trial ceiling.
    assert!(
        trial < 64,
        "derived salt took {trial} trials, unexpectedly many"
    );
}

#[test]
fn s2_signing_is_byte_identical_when_repeated() {
    // This is what makes a crash between signing and broadcasting survivable:
    // re-running produces the same signature, so the retry is a rebroadcast and
    // not a second signature from a one-time key.
    let digest = [0x42; DIGEST_LEN];
    let (a, ta) = sign_at(5, &digest);
    let (b, tb) = sign_at(5, &digest);
    assert_eq!(a.to_bytes(), b.to_bytes(), "signing must be reproducible");
    assert_eq!(ta, tb);
}

#[test]
fn s3_verifying_key_is_stable_across_derivations() {
    // The publisher asserts the locally derived key for `seq` equals the feed's
    // on-chain `current_key` before signing (threat-model T6). That check is
    // only meaningful if derivation is stable.
    let first: [u8; WOTS_KEY_LEN] = key_at(3).verifying_key().to_bytes();
    let second: [u8; WOTS_KEY_LEN] = key_at(3).verifying_key().to_bytes();
    assert_eq!(first, second);
    // And distinct positions must expose distinct public keys, or rotation
    // would be a no-op.
    assert_ne!(first, key_at(4).verifying_key().to_bytes());
}

#[test]
fn s4_a_position_cannot_verify_another_positions_signature() {
    let digest = [0x42; DIGEST_LEN];
    let (sig_at_1, _) = sign_at(1, &digest);
    assert!(
        key_at(0)
            .verifying_key()
            .verify(&digest, &sig_at_1)
            .is_err(),
        "position 0's key must not accept position 1's signature"
    );
    assert!(
        key_at(2)
            .verifying_key()
            .verify(&digest, &sig_at_1)
            .is_err(),
        "position 2's key must not accept position 1's signature"
    );
}

#[test]
fn s5_same_position_different_message_yields_a_different_signature() {
    // Documents the hazard rather than a safety property: these two signatures
    // come from the SAME one-time key, and releasing both is what lets an
    // attacker forge. Only on-chain `seq` discipline prevents it -- the
    // signing code cannot.
    let (a, _) = sign_at(9, &[0x01; DIGEST_LEN]);
    let (b, _) = sign_at(9, &[0x02; DIGEST_LEN]);
    assert_ne!(a.to_bytes(), b.to_bytes());
}
