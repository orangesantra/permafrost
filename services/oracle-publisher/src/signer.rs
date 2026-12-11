//! Key derivation and signing.
//!
//! Two signatures cover one message: a Winternitz one-time signature the
//! program verifies on-chain, and an ML-DSA-65 attestation for off-chain
//! consumers. Both sign exactly [`PriceUpdate::canonical_bytes`] — the same
//! bytes, so a browser checking the attestation is checking what the chain
//! checked. `gates/g2-mldsa` proved the browser agrees on those bytes.
//!
//! The rule this module exists to enforce: **the on-chain `seq` is the key
//! position.** There is no local counter. Before signing, the key derived for
//! `seq` must equal the `current_key` the feed already holds; if it does not,
//! the seed or the feed_id is wrong and signing would burn a position against
//! a key nobody will accept. That check is T6 in `docs/threat-model.md`.

use ml_dsa::{MlDsa65, SigningKey};
use pq_core::{
    derive_salt, derive_wots_material, PriceUpdate, DIGEST_LEN, PRICE_MSG_LEN, SEED_LEN,
    WOTS_KEY_LEN, WOTS_SIG_LEN,
};
use solana_winternitz::hazmat::{OneTime, SecretKey, MAX_TRIALS};

/// ML-DSA-65 verifying key length (FIPS 204), confirmed by `gates/g2-mldsa`.
pub const MLDSA_PUBKEY_LEN: usize = 1952;
/// ML-DSA-65 signature length.
pub const MLDSA_SIG_LEN: usize = 3309;
/// FIPS 204 context string. Empty, which is what noble uses by default.
const MLDSA_CTX: &[u8] = b"";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{var} is not set")]
    MissingSeed { var: &'static str },
    /// Deliberately does not echo the value.
    #[error("{var} must be 64 hex characters (32 bytes)")]
    MalformedSeed { var: &'static str },
    #[error("derived material for position {seq} was rejected by solana-winternitz")]
    BadMaterial { seq: u64 },
    #[error(
        "key mismatch at seq {seq}: this seed derives {derived}, but the feed holds {on_chain}. \
         Refusing to sign — the seed, the feed_id or the feed address is wrong."
    )]
    KeyMismatch {
        seq: u64,
        derived: String,
        on_chain: String,
    },
    #[error("no derived salt met the target sum in {MAX_TRIALS} trials at seq {seq}")]
    SaltExhausted { seq: u64 },
    /// Unreachable in any real run -- 2^64 positions -- but the alternative to
    /// an error here is wrapping to a position whose key has already signed.
    #[error("key position {seq} is the last one; there is no seq + 1 to commit to")]
    PositionExhausted { seq: u64 },
}

/// What to sign, before the key position is known.
#[derive(Debug, Clone, Copy)]
pub struct PriceFields {
    pub price: i64,
    pub expo: i32,
    pub liquidity_usd: u64,
    pub source_ts: i64,
    pub publish_ts: i64,
}

/// A signed update, ready to submit and to publish as an attestation.
///
/// Everything here is public by design: the payload and both signatures are
/// served over HTTP, so deriving `Debug` cannot leak key material.
#[derive(Debug, Clone)]
pub struct SignedUpdate {
    /// The canonical bytes both signatures cover.
    pub payload: [u8; PRICE_MSG_LEN],
    pub digest: [u8; DIGEST_LEN],
    /// Verifying key for `seq + 1`, committed to inside `payload`.
    pub next_key: [u8; WOTS_KEY_LEN],
    pub wots_signature: [u8; WOTS_SIG_LEN],
    pub mldsa_signature: Vec<u8>,
    /// Which derived salt candidate met the target sum. Recorded because
    /// signing is a pure function: the same inputs must reproduce this.
    pub salt_trial: u32,
}

pub struct Signer {
    wots_seed: [u8; SEED_LEN],
    mldsa: SigningKey<MlDsa65>,
    mldsa_pubkey: Vec<u8>,
    publisher_id: [u8; 32],
}

fn seed_from_env(var: &'static str) -> Result<[u8; SEED_LEN], Error> {
    let raw = std::env::var(var)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or(Error::MissingSeed { var })?;
    let bytes = decode_hex32(raw.trim()).ok_or(Error::MalformedSeed { var })?;
    Ok(bytes)
}

/// Parse a 32-byte hex seed. Public so a caller can supply a vault seed that
/// came from a recovery phrase instead of the publisher's environment.
pub fn decode_seed_hex(s: &str) -> Option<[u8; SEED_LEN]> {
    decode_hex32(s.trim())
}

fn decode_hex32(s: &str) -> Option<[u8; SEED_LEN]> {
    if s.len() != SEED_LEN * 2 {
        return None;
    }
    let mut out = [0u8; SEED_LEN];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Signer {
    /// Build from `ORACLE_WOTS_SEED_HEX` and `ORACLE_MLDSA_SEED_HEX`.
    pub fn from_env() -> Result<Self, Error> {
        let wots_seed = seed_from_env("ORACLE_WOTS_SEED_HEX")?;
        let mldsa_seed = seed_from_env("ORACLE_MLDSA_SEED_HEX")?;
        Ok(Self::new(wots_seed, mldsa_seed))
    }

    pub fn new(wots_seed: [u8; SEED_LEN], mldsa_seed: [u8; SEED_LEN]) -> Self {
        let mldsa = SigningKey::<MlDsa65>::from_seed(&mldsa_seed.into());
        let encoded = mldsa.expanded_key().verifying_key().encode();
        let mldsa_pubkey: Vec<u8> = AsRef::<[u8]>::as_ref(&encoded).to_vec();
        let publisher_id = pq_core::publisher_id(&mldsa_pubkey);
        Self {
            wots_seed,
            mldsa,
            mldsa_pubkey,
            publisher_id,
        }
    }

    /// Swap the WOTS seed, keeping the ML-DSA identity.
    ///
    /// A vault created in the browser derives its keys from the user's recovery
    /// phrase, not from `ORACLE_WOTS_SEED_HEX`. This lets the CLI act as that
    /// user — which is how the browser path gets exercised against devnet
    /// before the frontend exists. Vault actions never use ML-DSA, so the
    /// publisher identity is irrelevant here but is left intact rather than
    /// zeroed, so logs stay truthful about which publisher is running.
    pub fn with_wots_seed(mut self, wots_seed: [u8; SEED_LEN]) -> Self {
        self.wots_seed = wots_seed;
        self
    }

    /// `keccak256(ml-dsa pubkey)`, which the feed stores.
    pub fn publisher_id(&self) -> [u8; 32] {
        self.publisher_id
    }

    pub fn mldsa_pubkey(&self) -> &[u8] {
        &self.mldsa_pubkey
    }

    fn secret_at(&self, feed_id: &[u8; 32], seq: u64) -> Result<SecretKey, Error> {
        let m = derive_wots_material(&self.wots_seed, feed_id, seq);
        SecretKey::from_secrets(m.secrets(), m.parameter()).map_err(|_| Error::BadMaterial { seq })
    }

    /// Verifying key for a position. Used to build `key0` for `init_feed` and
    /// to check the feed before signing.
    pub fn verifying_key_at(
        &self,
        feed_id: &[u8; 32],
        seq: u64,
    ) -> Result<[u8; WOTS_KEY_LEN], Error> {
        Ok(self.secret_at(feed_id, seq)?.verifying_key().to_bytes())
    }

    /// Sign an update for position `seq`.
    ///
    /// `on_chain_current_key` is the feed's `current_key`, and it is checked
    /// against the derived key before any signing happens (T6).
    #[allow(clippy::too_many_arguments)]
    pub fn sign_price_update(
        &self,
        program_id: &[u8; 32],
        feed: &[u8; 32],
        feed_id: &[u8; 32],
        seq: u64,
        fields: PriceFields,
        on_chain_current_key: &[u8; WOTS_KEY_LEN],
    ) -> Result<SignedUpdate, Error> {
        let secret = self.secret_at(feed_id, seq)?;
        let derived = secret.verifying_key().to_bytes();
        // T6. Nothing below this line is reversible, so it comes first.
        if &derived != on_chain_current_key {
            return Err(Error::KeyMismatch {
                seq,
                derived: hex(&derived),
                on_chain: hex(on_chain_current_key),
            });
        }

        let next = seq.checked_add(1).ok_or(Error::PositionExhausted { seq })?;
        let next_key = self.verifying_key_at(feed_id, next)?;
        let update = PriceUpdate {
            program_id,
            feed,
            seq,
            price: fields.price,
            expo: fields.expo,
            liquidity_usd: fields.liquidity_usd,
            source_ts: fields.source_ts,
            publish_ts: fields.publish_ts,
            next_key: &next_key,
        };
        let payload = update.canonical_bytes();
        let digest = update.digest();

        // Salts are derived, not sampled, so a crash between signing and
        // broadcast can reproduce this signature byte for byte instead of
        // signing again at a spent position (docs/decisions.md D9).
        let mut signed = None;
        for trial in 0..MAX_TRIALS {
            let salt = derive_salt(&self.wots_seed, feed_id, seq, &digest, trial);
            if let Some(sig) = secret.sign_at_with_salt(0, &digest, &salt) {
                signed = Some((sig.to_bytes(), trial));
                break;
            }
        }
        let (wots_signature, salt_trial) = signed.ok_or(Error::SaltExhausted { seq })?;

        // Deterministic, so the attestation for a given update is stable.
        let mldsa_signature = self
            .mldsa
            .expanded_key()
            .sign_deterministic(&payload, MLDSA_CTX)
            .expect("deterministic ML-DSA signing cannot fail with an empty context")
            .encode();

        Ok(SignedUpdate {
            payload,
            digest,
            next_key,
            wots_signature,
            mldsa_signature: AsRef::<[u8]>::as_ref(&mldsa_signature).to_vec(),
            salt_trial,
        })
    }
}

// ---------------------------------------------------------------------------
// Vault actions
// ---------------------------------------------------------------------------

/// A signed vault action, ready to submit.
#[derive(Debug, Clone)]
pub struct SignedVaultAction {
    pub payload: [u8; pq_core::VAULT_MSG_LEN],
    pub digest: [u8; DIGEST_LEN],
    pub next_key: [u8; WOTS_KEY_LEN],
    pub wots_signature: [u8; WOTS_SIG_LEN],
    pub salt_trial: u32,
}

impl Signer {
    /// Sign a vault action at position `seq`.
    ///
    /// `domain` is the vault's KDF domain — the slot `feed_id` fills for feeds.
    /// `on_chain_current_key` is checked against the derived key first (T6), so
    /// a wrong seed or domain cannot spend a key position on a signature the
    /// program will reject.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_vault_action(
        &self,
        program_id: &[u8; 32],
        vault: &[u8; 32],
        domain: &[u8; 32],
        seq: u64,
        action: pq_core::VaultActionKind,
        amount: u64,
        destination: &[u8; 32],
        on_chain_current_key: &[u8; WOTS_KEY_LEN],
    ) -> Result<SignedVaultAction, Error> {
        let secret = self.secret_at(domain, seq)?;
        let derived = secret.verifying_key().to_bytes();
        // T6, before anything irreversible.
        if &derived != on_chain_current_key {
            return Err(Error::KeyMismatch {
                seq,
                derived: hex(&derived),
                on_chain: hex(on_chain_current_key),
            });
        }

        let next = seq.checked_add(1).ok_or(Error::PositionExhausted { seq })?;
        let next_key = self.verifying_key_at(domain, next)?;
        let vault_action = pq_core::VaultAction {
            program_id,
            vault,
            seq,
            action,
            amount,
            destination,
            next_key: &next_key,
        };
        let payload = vault_action.canonical_bytes();
        let digest = vault_action.digest();

        let mut signed = None;
        for trial in 0..MAX_TRIALS {
            let salt = derive_salt(&self.wots_seed, domain, seq, &digest, trial);
            if let Some(sig) = secret.sign_at_with_salt(0, &digest, &salt) {
                signed = Some((sig.to_bytes(), trial));
                break;
            }
        }
        let (wots_signature, salt_trial) = signed.ok_or(Error::SaltExhausted { seq })?;

        Ok(SignedVaultAction {
            payload,
            digest,
            next_key,
            wots_signature,
            salt_trial,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_winternitz::{Signature, VerifyingKey};

    const WOTS_SEED: [u8; SEED_LEN] = *b"publisher-test-wots-seed-32byte!";
    const MLDSA_SEED: [u8; SEED_LEN] = *b"publisher-test-mldsa-seed-32byt!";
    const PROGRAM: [u8; 32] = *b"permafrost-test-program-32bytes!";
    const FEED: [u8; 32] = *b"permafrost-test-feed-addr-32byt!";

    fn signer() -> Signer {
        Signer::new(WOTS_SEED, MLDSA_SEED)
    }

    fn fields() -> PriceFields {
        PriceFields {
            price: 132_218_473,
            expo: -6,
            liquidity_usd: 4_367_414,
            source_ts: 1_765_238_400,
            publish_ts: 1_765_238_430,
        }
    }

    fn feed_id() -> [u8; 32] {
        pq_core::feed_id_from_label("SPCX/USD")
    }

    fn sign_at(s: &Signer, seq: u64, f: PriceFields) -> Result<SignedUpdate, Error> {
        let fid = feed_id();
        let current = s.verifying_key_at(&fid, seq).unwrap();
        s.sign_price_update(&PROGRAM, &FEED, &fid, seq, f, &current)
    }

    #[test]
    fn w1_a_signed_update_verifies_with_the_key_the_feed_holds() {
        let s = signer();
        let fid = feed_id();
        let current = s.verifying_key_at(&fid, 4).unwrap();
        let u = sign_at(&s, 4, fields()).unwrap();

        VerifyingKey::from_bytes(&current)
            .verify(&u.digest, &Signature::from_bytes(&u.wots_signature))
            .expect("the program will run exactly this check");
        assert_eq!(u.payload.len(), PRICE_MSG_LEN);
        assert_eq!(u.wots_signature.len(), WOTS_SIG_LEN);
        assert_eq!(u.mldsa_signature.len(), MLDSA_SIG_LEN);
    }

    #[test]
    fn w2_the_t6_check_refuses_a_key_the_feed_does_not_hold() {
        // The single most valuable check here: a wrong seed or feed_id would
        // otherwise spend a key position producing a signature nothing accepts.
        let s = signer();
        let fid = feed_id();
        let wrong = s.verifying_key_at(&fid, 99).unwrap();
        let err = s
            .sign_price_update(&PROGRAM, &FEED, &fid, 4, fields(), &wrong)
            .unwrap_err();
        assert!(matches!(err, Error::KeyMismatch { seq: 4, .. }), "{err}");

        // A different feed_id under the same seed must also be refused.
        let other = pq_core::feed_id_from_label("SOL/USD");
        let current_other = s.verifying_key_at(&other, 4).unwrap();
        let err = s
            .sign_price_update(&PROGRAM, &FEED, &fid, 4, fields(), &current_other)
            .unwrap_err();
        assert!(matches!(err, Error::KeyMismatch { .. }), "{err}");
    }

    #[test]
    fn w3_the_payload_commits_to_the_next_position_key() {
        // The program rotates to next_key without trusting the submitter, so
        // next_key must be the key for seq+1 and appear in the signed bytes.
        let s = signer();
        let fid = feed_id();
        let u = sign_at(&s, 4, fields()).unwrap();
        assert_eq!(u.next_key, s.verifying_key_at(&fid, 5).unwrap());
        assert!(
            u.payload
                .windows(WOTS_KEY_LEN)
                .any(|w| w == u.next_key.as_slice()),
            "next_key must be covered by the signature"
        );
    }

    #[test]
    fn w4_signing_the_same_update_twice_is_byte_identical() {
        // What makes a crash between signing and broadcast survivable: the
        // retry is a rebroadcast, not a second signature from a one-time key.
        let s = signer();
        let a = sign_at(&s, 7, fields()).unwrap();
        let b = sign_at(&s, 7, fields()).unwrap();
        assert_eq!(a.wots_signature, b.wots_signature);
        assert_eq!(a.mldsa_signature, b.mldsa_signature);
        assert_eq!(a.salt_trial, b.salt_trial);
        assert_eq!(a.payload, b.payload);
    }

    #[test]
    fn w5_a_different_price_at_the_same_position_is_a_different_signature() {
        // Documents the hazard the write-ahead record exists to prevent: the
        // code will happily do this, and two signatures from one position let
        // anyone forge a third. Only pending/ stops it.
        let s = signer();
        let a = sign_at(&s, 7, fields()).unwrap();
        let b = sign_at(
            &s,
            7,
            PriceFields {
                price: 1,
                ..fields()
            },
        )
        .unwrap();
        assert_ne!(a.wots_signature, b.wots_signature);
        assert_ne!(a.digest, b.digest);
    }

    #[test]
    fn w6_publisher_id_is_keccak_of_the_mldsa_key_and_the_sizes_are_fips_204() {
        let s = signer();
        assert_eq!(s.mldsa_pubkey().len(), MLDSA_PUBKEY_LEN);
        assert_eq!(s.publisher_id(), pq_core::publisher_id(s.mldsa_pubkey()));
        // Stable across construction, or feeds would be orphaned on restart.
        assert_eq!(s.publisher_id(), signer().publisher_id());
        // And bound to the seed.
        assert_ne!(
            s.publisher_id(),
            Signer::new(WOTS_SEED, [0x01; SEED_LEN]).publisher_id()
        );
    }

    #[test]
    fn w7_positions_are_independent() {
        let s = signer();
        let fid = feed_id();
        let k4 = s.verifying_key_at(&fid, 4).unwrap();
        let k5 = s.verifying_key_at(&fid, 5).unwrap();
        assert_ne!(k4, k5);
        // A signature from position 4 must not verify under position 5's key.
        let u = sign_at(&s, 4, fields()).unwrap();
        assert!(VerifyingKey::from_bytes(&k5)
            .verify(&u.digest, &Signature::from_bytes(&u.wots_signature))
            .is_err());
    }

    #[test]
    fn w8_a_malformed_seed_is_rejected_without_echoing_it() {
        assert!(decode_hex32("").is_none());
        assert!(decode_hex32("aabb").is_none());
        assert!(decode_hex32(&"zz".repeat(32)).is_none());
        assert!(decode_hex32(&"ab".repeat(32)).is_some());
        // The error text must not contain the value.
        let e = Error::MalformedSeed {
            var: "ORACLE_WOTS_SEED_HEX",
        };
        assert!(!e.to_string().contains("ab"));
    }
}
