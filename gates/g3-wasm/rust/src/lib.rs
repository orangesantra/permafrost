//! Gate G3: can a Winternitz vault withdrawal be signed in the browser?
//!
//! The vault's quantum-safe path needs the owner to sign a `VaultAction` with a
//! one-time key. If that cannot happen client-side, the fallback is a CLI
//! signer, which makes the demo much weaker. So this crate compiles the signer
//! to `wasm32-unknown-unknown` and the gate checks that WASM and native produce
//! *byte-identical* output from the same seed.
//!
//! Byte-identical is the bar, not merely "both verify". The digest runs through
//! Keccak-256, which `solana-keccak-hasher` implements with the `sol_keccak256`
//! syscall on SBF and the `sha3` crate elsewhere. Only comparing bytes proves
//! the browser and the publisher agree.

use pq_core::{
    derive_salt, derive_wots_material, VaultAction, VaultActionKind, DIGEST_LEN, SEED_LEN,
    WOTS_KEY_LEN, WOTS_SIG_LEN,
};
use solana_winternitz::hazmat::{OneTime, SecretKey, MAX_TRIALS};
use wasm_bindgen::prelude::*;

/// Everything the caller needs to submit a `withdraw_pq` transaction.
pub struct SignedVaultAction {
    pub verifying_key: [u8; WOTS_KEY_LEN],
    pub next_key: [u8; WOTS_KEY_LEN],
    pub digest: [u8; DIGEST_LEN],
    pub signature: [u8; WOTS_SIG_LEN],
    /// Which derived salt candidate met the target sum. Recorded so a mismatch
    /// between platforms is visible rather than silent.
    pub trial: u32,
    pub message: [u8; pq_core::VAULT_MSG_LEN],
}

fn key_at(seed: &[u8; SEED_LEN], domain: &[u8; 32], seq: u64) -> SecretKey {
    let m = derive_wots_material(seed, domain, seq);
    SecretKey::from_secrets(m.secrets(), m.parameter()).expect("derived material must be valid")
}

/// Sign a SOL withdrawal at key position `seq`.
///
/// `domain` is the 32-byte KDF domain for this key chain — the vault's id, the
/// same slot `feed_id` occupies for oracle feeds.
pub fn sign_withdraw_sol(
    seed: &[u8; SEED_LEN],
    domain: &[u8; 32],
    program_id: &[u8; 32],
    vault: &[u8; 32],
    seq: u64,
    amount: u64,
    destination: &[u8; 32],
) -> Result<SignedVaultAction, &'static str> {
    let sk = key_at(seed, domain, seq);
    // The message commits to the key that replaces this one, so a verifier can
    // rotate without trusting the submitter.
    let next_key = key_at(seed, domain, seq + 1).verifying_key().to_bytes();

    let action = VaultAction {
        program_id,
        vault,
        seq,
        action: VaultActionKind::WithdrawSol,
        amount,
        destination,
        next_key: &next_key,
    };
    // Both from the shipped definition, so the gate cannot pass against a
    // second encoding that only exists here.
    let message = action.canonical_bytes();
    let digest = action.digest();

    for trial in 0..MAX_TRIALS {
        let salt = derive_salt(seed, domain, seq, &digest, trial);
        if let Some(sig) = sk.sign_at_with_salt(0, &digest, &salt) {
            return Ok(SignedVaultAction {
                verifying_key: sk.verifying_key().to_bytes(),
                next_key,
                digest,
                signature: sig.to_bytes(),
                trial,
                message,
            });
        }
    }
    Err("no derived salt met the target sum within MAX_TRIALS")
}

// ---------------------------------------------------------------------------
// Browser surface
// ---------------------------------------------------------------------------

fn parse32(label: &str, hex_str: &str) -> Result<[u8; 32], JsValue> {
    let raw = hex::decode(hex_str).map_err(|e| JsValue::from_str(&format!("{label}: {e}")))?;
    raw.try_into()
        .map_err(|_| JsValue::from_str(&format!("{label}: expected 32 bytes")))
}

/// Sign a SOL withdrawal and return the result as JSON.
///
/// Strings rather than `u64`, so callers need no BigInt plumbing.
#[wasm_bindgen]
pub fn sign_withdraw_sol_json(
    seed_hex: &str,
    domain_hex: &str,
    program_id_hex: &str,
    vault_hex: &str,
    seq: &str,
    amount: &str,
    destination_hex: &str,
) -> Result<String, JsValue> {
    let seed = parse32("seed", seed_hex)?;
    let domain = parse32("domain", domain_hex)?;
    let program_id = parse32("program_id", program_id_hex)?;
    let vault = parse32("vault", vault_hex)?;
    let destination = parse32("destination", destination_hex)?;
    let seq: u64 = seq
        .parse()
        .map_err(|_| JsValue::from_str("seq: not a u64"))?;
    let amount: u64 = amount
        .parse()
        .map_err(|_| JsValue::from_str("amount: not a u64"))?;

    let s = sign_withdraw_sol(
        &seed,
        &domain,
        &program_id,
        &vault,
        seq,
        amount,
        &destination,
    )
    .map_err(JsValue::from_str)?;

    Ok(format!(
        concat!(
            "{{\"verifying_key\":\"{}\",\"next_key\":\"{}\",\"digest\":\"{}\",",
            "\"signature\":\"{}\",\"trial\":{},\"message\":\"{}\"}}"
        ),
        hex::encode(s.verifying_key),
        hex::encode(s.next_key),
        hex::encode(s.digest),
        hex::encode(s.signature),
        s.trial,
        hex::encode(s.message),
    ))
}

/// Reported so the gate can prove which target produced a given result.
#[wasm_bindgen]
pub fn build_target() -> String {
    if cfg!(target_arch = "wasm32") {
        "wasm32".into()
    } else {
        "native".into()
    }
}
