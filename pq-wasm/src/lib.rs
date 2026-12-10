//! Permafrost's browser client: Winternitz signing and vault key derivation.
//!
//! # Why this exists
//!
//! The vault's quantum-safe path is authorised by a Winternitz one-time
//! signature, not by the wallet. Phantom pays the fee; it cannot change what
//! was signed, and it never sees the key. So the signing has to happen in the
//! page, which means this crate.
//!
//! `gates/g3-wasm` proved that is possible. This is the shipped version of it,
//! widened to everything the UI needs: creating a vault (a recovery phrase and
//! the first key), withdrawing, locking down, and re-checking a signature
//! locally so the oracle page can show a tampered payload being rejected.
//!
//! # Byte-equality is the contract
//!
//! Every signed layout comes from [`pq_core`], never from a second encoding
//! here — a signer/verifier mismatch is unfixable once a vault holds funds.
//! `run.sh` builds this for `wasm32` and runs the same inputs natively, then
//! diffs the output byte for byte. "Both verify" is not the bar; identical
//! bytes is, because the digest goes through Keccak-256 and
//! `solana-keccak-hasher` uses a different implementation on each target.
//!
//! # What callers must not get wrong
//!
//! A Winternitz key signs **exactly once**. `seq` is the key position and the
//! vault's on-chain `seq` is the only authority on what it currently is: read
//! it, sign at it, and never reuse it. Two signatures from one position let
//! anyone forge a third.

#![forbid(unsafe_code)]

pub mod recovery;

use pq_core::{
    derive_salt, derive_wots_material, VaultAction, VaultActionKind, DIGEST_LEN, SEED_LEN,
    VAULT_MSG_LEN, WOTS_KEY_LEN, WOTS_SIG_LEN,
};
use solana_winternitz::{
    hazmat::{OneTime, SecretKey, MAX_TRIALS},
    Signature, VerifyingKey,
};
use wasm_bindgen::prelude::*;

/// Everything the caller needs to submit a vault transaction.
pub struct SignedVaultAction {
    pub verifying_key: [u8; WOTS_KEY_LEN],
    pub next_key: [u8; WOTS_KEY_LEN],
    pub digest: [u8; DIGEST_LEN],
    pub signature: [u8; WOTS_SIG_LEN],
    /// Which derived salt candidate met the target sum. Recorded so a mismatch
    /// between platforms is visible rather than silent.
    pub trial: u32,
    pub message: [u8; VAULT_MSG_LEN],
}

fn key_at(seed: &[u8; SEED_LEN], domain: &[u8; 32], seq: u64) -> SecretKey {
    let m = derive_wots_material(seed, domain, seq);
    SecretKey::from_secrets(m.secrets(), m.parameter()).expect("derived material must be valid")
}

/// Sign a vault action at key position `seq`.
///
/// `domain` is the 32-byte KDF domain for this key chain — the slot `feed_id`
/// occupies for oracle feeds. One phrase plus one domain is one key chain, so
/// two vaults sharing both would share one-time keys.
///
/// The parameters are the fields of a `VaultAction` and nothing else. Bundling
/// them into a struct would read better but let a caller build a half-filled
/// one; every field here is required to produce a signature.
#[allow(clippy::too_many_arguments)]
pub fn sign_vault_action(
    seed: &[u8; SEED_LEN],
    domain: &[u8; 32],
    program_id: &[u8; 32],
    vault: &[u8; 32],
    seq: u64,
    action: VaultActionKind,
    amount: u64,
    destination: &[u8; 32],
) -> Result<SignedVaultAction, &'static str> {
    let sk = key_at(seed, domain, seq);
    // The message commits to the key that replaces this one, so the program can
    // rotate without trusting the submitter.
    let next_key = key_at(seed, domain, seq + 1).verifying_key().to_bytes();

    let vault_action = VaultAction {
        program_id,
        vault,
        seq,
        action,
        amount,
        destination,
        next_key: &next_key,
    };
    // From the shipped definition, so this crate cannot drift into a second
    // encoding that only works against itself.
    let message = vault_action.canonical_bytes();
    let digest = vault_action.digest();

    // Salts are derived, not sampled, so re-signing identical inputs
    // reproduces identical bytes instead of burning the position
    // (docs/decisions.md D9).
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
//
// Byte strings cross as hex and integers as decimal strings, so callers need
// no BigInt or Uint8Array plumbing and a value cannot be silently truncated
// through a JS number. Every `*_hex` argument is unprefixed.

fn parse_hex<const N: usize>(label: &str, hex_str: &str) -> Result<[u8; N], JsValue> {
    let raw = hex::decode(hex_str.trim())
        .map_err(|e| JsValue::from_str(&format!("{label}: not hex: {e}")))?;
    raw.try_into()
        .map_err(|_| JsValue::from_str(&format!("{label}: expected {N} bytes")))
}

fn parse_u64(label: &str, s: &str) -> Result<u64, JsValue> {
    s.trim()
        .parse()
        .map_err(|_| JsValue::from_str(&format!("{label}: not an unsigned integer")))
}

/// Generate a 24-word recovery phrase from platform randomness.
///
/// Anyone holding these words controls the vault. They are generated here and
/// never leave the page.
#[wasm_bindgen]
pub fn generate_recovery_phrase() -> Result<String, JsValue> {
    recovery::generate().map_err(|e| JsValue::from_str(&e.to_string()))
}

/// Validate a recovery phrase and return its 32-byte seed as hex.
///
/// Rejects a mistyped word via the BIP-39 checksum rather than deriving a
/// different seed, which would show an empty vault and look like lost funds.
#[wasm_bindgen]
pub fn recovery_phrase_to_seed(phrase: &str) -> Result<String, JsValue> {
    recovery::to_seed(phrase)
        .map(hex::encode)
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// The KDF domain for a vault's key chain, from a label.
///
/// Pass `""` when a phrase backs exactly one vault, which is what the create
/// flow does. **Two vaults derived from one phrase must use different labels**,
/// or they share one-time keys and signing either one forges the other.
#[wasm_bindgen]
pub fn vault_domain(label: &str) -> String {
    hex::encode(pq_core::feed_id_from_label(label))
}

/// The verifying key at position `seq`, as hex.
///
/// Position 0 is the key a vault's address commits to. Later positions are what
/// the UI shows as "quantum key in use".
#[wasm_bindgen]
pub fn vault_key_at(seed_hex: &str, domain_hex: &str, seq: &str) -> Result<String, JsValue> {
    let seed = parse_hex::<SEED_LEN>("seed", seed_hex)?;
    let domain = parse_hex::<32>("domain", domain_hex)?;
    let seq = parse_u64("seq", seq)?;
    Ok(hex::encode(
        key_at(&seed, &domain, seq).verifying_key().to_bytes(),
    ))
}

/// The PDA seed a vault's address is derived from, as hex.
///
/// The caller finds the address with these seeds:
/// `["vault", <this hash>]`. The policy is inside the address, so nobody can
/// occupy it first with different settings.
#[wasm_bindgen]
pub fn vault_seed_hash(
    key0_hex: &str,
    owner_hex: &str,
    feed_hex: &str,
    daily_limit_usd_e6: &str,
) -> Result<String, JsValue> {
    let key0 = parse_hex::<WOTS_KEY_LEN>("key0", key0_hex)?;
    let owner = parse_hex::<32>("owner", owner_hex)?;
    let feed = parse_hex::<32>("feed", feed_hex)?;
    let limit = parse_u64("daily_limit_usd_e6", daily_limit_usd_e6)?;
    Ok(hex::encode(pq_core::vault_seed_hash(
        &key0, &owner, &feed, limit,
    )))
}

/// The PDA seed prefix, so the caller does not hardcode it.
#[wasm_bindgen]
pub fn vault_seed_prefix() -> String {
    "vault".into()
}

fn signed_json(s: &SignedVaultAction) -> String {
    format!(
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
    )
}

#[allow(clippy::too_many_arguments)]
fn sign_json(
    seed_hex: &str,
    domain_hex: &str,
    program_id_hex: &str,
    vault_hex: &str,
    seq: &str,
    action: VaultActionKind,
    amount: u64,
    destination: &[u8; 32],
) -> Result<String, JsValue> {
    let seed = parse_hex::<SEED_LEN>("seed", seed_hex)?;
    let domain = parse_hex::<32>("domain", domain_hex)?;
    let program_id = parse_hex::<32>("program_id", program_id_hex)?;
    let vault = parse_hex::<32>("vault", vault_hex)?;
    let seq = parse_u64("seq", seq)?;
    sign_vault_action(
        &seed,
        &domain,
        &program_id,
        &vault,
        seq,
        action,
        amount,
        destination,
    )
    .map(|s| signed_json(&s))
    .map_err(JsValue::from_str)
}

/// Sign a SOL withdrawal. `seq` must equal the vault's on-chain `seq`.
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
    let destination = parse_hex::<32>("destination", destination_hex)?;
    let amount = parse_u64("amount", amount)?;
    sign_json(
        seed_hex,
        domain_hex,
        program_id_hex,
        vault_hex,
        seq,
        VaultActionKind::WithdrawSol,
        amount,
        &destination,
    )
}

/// Sign a lockdown: the Ed25519 hot key loses every withdrawal right, for good.
///
/// Amount and destination are zero, and both are covered by the signature, so
/// this can never be replayed as a withdrawal.
#[wasm_bindgen]
pub fn sign_lockdown_json(
    seed_hex: &str,
    domain_hex: &str,
    program_id_hex: &str,
    vault_hex: &str,
    seq: &str,
) -> Result<String, JsValue> {
    sign_json(
        seed_hex,
        domain_hex,
        program_id_hex,
        vault_hex,
        seq,
        VaultActionKind::Lockdown,
        0,
        &[0u8; 32],
    )
}

/// Check a Winternitz signature against a key and digest, exactly as the
/// program does.
///
/// The oracle page uses this for its tamper toggle: flip a byte of the payload
/// and this returns false, which is the same rejection the chain would give.
#[wasm_bindgen]
pub fn wots_verify(key_hex: &str, digest_hex: &str, signature_hex: &str) -> Result<bool, JsValue> {
    let key = parse_hex::<WOTS_KEY_LEN>("key", key_hex)?;
    let digest = parse_hex::<DIGEST_LEN>("digest", digest_hex)?;
    let signature = parse_hex::<WOTS_SIG_LEN>("signature", signature_hex)?;
    let key =
        VerifyingKey::ref_from_bytes(&key).map_err(|_| JsValue::from_str("key: malformed"))?;
    let sig = Signature::ref_from_bytes(&signature)
        .map_err(|_| JsValue::from_str("signature: malformed"))?;
    Ok(key.verify(&digest, sig).is_ok())
}

/// Keccak-256 of arbitrary hex bytes.
///
/// The digest a Winternitz signature actually covers is the Keccak of the
/// canonical payload, so the oracle page needs this to check an attestation it
/// was served.
#[wasm_bindgen]
pub fn keccak256(data_hex: &str) -> Result<String, JsValue> {
    let raw = hex::decode(data_hex.trim())
        .map_err(|e| JsValue::from_str(&format!("data: not hex: {e}")))?;
    Ok(hex::encode(pq_core::keccak256(&raw)))
}

/// What a lamport withdrawal costs against the hot key's daily cap, USD x 1e6.
///
/// The same `pq_core` function the program runs, so the amount the page shows
/// as "this spends $X of your $Y" is the amount the program will charge. A
/// second implementation in TypeScript would disagree somewhere, and the user
/// would meet the disagreement as a `DailyLimitExceeded` on a withdrawal the
/// page had just called affordable. Rounds up, so dust is never free.
#[wasm_bindgen]
pub fn usd_e6_for_lamports(lamports: &str, price: &str, expo: i32) -> Result<String, JsValue> {
    let lamports = parse_u64("lamports", lamports)?;
    let price: i64 = price
        .parse()
        .map_err(|_| JsValue::from_str("price must be an integer mantissa"))?;
    pq_core::usd_e6_for_lamports(lamports, price, expo)
        .map(|usd| usd.to_string())
        .map_err(|e| JsValue::from_str(&format!("{e:?}")))
}

/// Target, version and the sizes callers budget against, as JSON.
#[wasm_bindgen]
pub fn build_info() -> String {
    format!(
        concat!(
            "{{\"target\":\"{}\",\"version\":\"{}\",\"wots_key_len\":{},",
            "\"wots_sig_len\":{},\"vault_msg_len\":{},\"price_msg_len\":{},\"digest_len\":{}}}"
        ),
        if cfg!(target_arch = "wasm32") {
            "wasm32"
        } else {
            "native"
        },
        env!("CARGO_PKG_VERSION"),
        WOTS_KEY_LEN,
        WOTS_SIG_LEN,
        VAULT_MSG_LEN,
        pq_core::PRICE_MSG_LEN,
        DIGEST_LEN,
    )
}

/// Run every deterministic export over fixed inputs and return the results.
///
/// Both targets call *this* function, so `run.sh` diffs one implementation's
/// output across two compilers rather than two hand-written harnesses that
/// could drift apart. `build_info`'s `target` field is deliberately excluded:
/// it is the one value that must differ.
#[wasm_bindgen]
pub fn parity_report() -> Result<String, JsValue> {
    // A standard all-zero-entropy BIP-39 phrase. Fixed so the expected seed is
    // a constant, not something this function computes two ways.
    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                          abandon abandon abandon abandon abandon abandon abandon abandon \
                          abandon abandon abandon abandon abandon abandon abandon art";
    let seed = recovery_phrase_to_seed(PHRASE)?;
    let domain = vault_domain("");
    let labelled = vault_domain("demo");
    let key0 = vault_key_at(&seed, &domain, "0")?;
    let key1 = vault_key_at(&seed, &domain, "1")?;
    let key9 = vault_key_at(&seed, &labelled, "9")?;

    let program_id = "0d1e7b9c2a4f60835d71e8c4a2b9306f5e8d1c7a4b2f90e36d8c5a1b7f4e2d93";
    let vault = "1111111111111111111111111111111111111111111111111111111111111111";
    let owner = "2222222222222222222222222222222222222222222222222222222222222222";
    let feed = "3333333333333333333333333333333333333333333333333333333333333333";
    let destination = "4444444444444444444444444444444444444444444444444444444444444444";

    let seed_hash = vault_seed_hash(&key0, owner, feed, "100000000")?;
    let withdraw = sign_withdraw_sol_json(
        &seed,
        &domain,
        program_id,
        vault,
        "3",
        "50000000",
        destination,
    )?;
    let lockdown = sign_lockdown_json(&seed, &domain, program_id, vault, "3")?;

    // Parse the signature back out of the JSON to check it, the same way the
    // page will: if these two disagree the export is useless even when the
    // bytes match across targets.
    let field = |json: &str, key: &str| -> String {
        let pat = format!("\"{key}\":\"");
        json.split(&pat)
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap_or("")
            .to_string()
    };
    let key_at_3 = vault_key_at(&seed, &domain, "3")?;
    let good = wots_verify(
        &key_at_3,
        &field(&withdraw, "digest"),
        &field(&withdraw, "signature"),
    )?;
    // A signature only authorises its own digest, so the lockdown signature
    // must not verify against the withdrawal's.
    let crossed = wots_verify(
        &key_at_3,
        &field(&withdraw, "digest"),
        &field(&lockdown, "signature"),
    )?;
    let digest_of_message = keccak256(&field(&withdraw, "message"))?;
    // 0.25 SOL at $187.23: the cap arithmetic must match across targets too,
    // or the page would promise a withdrawal the program refuses.
    let cap_cost = usd_e6_for_lamports("250000000", "18723", -2)?;

    let info = build_info();
    let info_without_target = info
        .split_once("\"version\"")
        .map(|(_, rest)| format!("{{\"version\"{rest}"))
        .unwrap_or_default();

    Ok(format!(
        concat!(
            "{{\n  \"seed\": \"{}\",\n  \"domain\": \"{}\",\n  \"domain_demo\": \"{}\",\n",
            "  \"key0\": \"{}\",\n  \"key1\": \"{}\",\n  \"key9_demo\": \"{}\",\n",
            "  \"vault_seed_hash\": \"{}\",\n  \"withdraw\": {},\n  \"lockdown\": {},\n",
            "  \"verify_own_digest\": {},\n  \"verify_crossed\": {},\n",
            "  \"keccak_of_message\": \"{}\",\n  \"usd_e6_for_lamports\": \"{}\",\n",
            "  \"build\": {}\n}}"
        ),
        seed,
        domain,
        labelled,
        key0,
        key1,
        key9,
        seed_hash,
        withdraw,
        lockdown,
        good,
        crossed,
        digest_of_message,
        cap_cost,
        info_without_target,
    ))
}
