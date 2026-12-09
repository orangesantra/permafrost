//! Gate G2: does an ML-DSA-65 signature produced in Rust verify in the browser?
//!
//! The browser needs to check the publisher's attestation, so Rust (`ml-dsa`)
//! and JS (`@noble/post-quantum`) must agree on three things: the key derived
//! from a seed, the bytes of a signature, and `keccak256(pubkey)`, which is the
//! `publisher_id` the program stores. This binary emits test vectors and can
//! verify one produced elsewhere.

use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature, SigningKey, VerifyingKey};
use pq_core::{PRICE_MSG_LEN, PriceUpdate, WOTS_KEY_LEN, publisher_id};

/// Fixed so the vectors are reproducible. Not a real key.
const SEED: [u8; 32] = *b"permafrost-g2-mldsa-seed-32byte!";
const PROGRAM_ID_B58: &str = "D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD";
/// FIPS 204 context string. Empty is the default and what noble uses.
const CTX: &[u8] = b"";

/// Deterministic filler, so both sides can rebuild the message independently.
fn filler<const N: usize>(tag: u8) -> [u8; N] {
    let mut out = [0u8; N];
    let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (tag as u64);
    for byte in out.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = (x >> 56) as u8;
    }
    out
}

/// A real `PriceUpdate`, encoded by pq-core. The gate must sign the bytes the
/// system actually signs, not a toy string.
fn message() -> [u8; PRICE_MSG_LEN] {
    let mut program_id = [0u8; 32];
    program_id.copy_from_slice(&bs58::decode(PROGRAM_ID_B58).into_vec().unwrap());
    let feed: [u8; 32] = filler(1);
    let next_key: [u8; WOTS_KEY_LEN] = filler(2);
    PriceUpdate {
        program_id: &program_id,
        feed: &feed,
        seq: 7,
        price: 132_218_473,
        expo: -6,
        liquidity_usd: 1_234_567,
        source_ts: 1_765_238_400,
        publish_ts: 1_765_238_430,
        next_key: &next_key,
    }
    .canonical_bytes()
}

fn export() {
    let sk = SigningKey::<MlDsa65>::from_seed(&SEED.into());
    let esk = sk.expanded_key();
    let vk = esk.verifying_key();
    let msg = message();
    let sig = esk
        .sign_deterministic(&msg, CTX)
        .expect("deterministic signing cannot fail with an empty context");

    let pk_bytes = vk.encode();
    let sig_bytes = sig.encode();
    let pk: &[u8] = pk_bytes.as_ref();
    let sig_enc: &[u8] = sig_bytes.as_ref();
    // Through pq-core, so the gate tests the shipped derivation, not a copy.
    let pub_id = publisher_id(pk);

    // Self-check before handing anything to JS: a vector that does not even
    // verify in its own language would make a JS failure meaningless.
    assert!(
        vk.verify_with_context(&msg, CTX, &sig),
        "rust signature does not verify in rust"
    );

    println!("{{");
    println!("  \"seed\": \"{}\",", hex::encode(SEED));
    println!("  \"ctx\": \"{}\",", hex::encode(CTX));
    println!("  \"msg\": \"{}\",", hex::encode(msg));
    println!("  \"pk\": \"{}\",", hex::encode(pk));
    println!("  \"sig\": \"{}\",", hex::encode(sig_enc));
    println!("  \"publisher_id\": \"{}\",", hex::encode(pub_id));
    println!("  \"pk_len\": {},", pk.len());
    println!("  \"sig_len\": {},", sig_enc.len());
    println!("  \"msg_len\": {}", msg.len());
    println!("}}");
}

/// Verify a signature produced by another implementation.
fn verify(pk_hex: &str, msg_hex: &str, sig_hex: &str) {
    let pk_raw = hex::decode(pk_hex).expect("pk hex");
    let msg = hex::decode(msg_hex).expect("msg hex");
    let sig_raw = hex::decode(sig_hex).expect("sig hex");

    let pk_enc: EncodedVerifyingKey<MlDsa65> = pk_raw[..]
        .try_into()
        .unwrap_or_else(|_| panic!("pk must be {} bytes, got {}", 1952, pk_raw.len()));
    let sig_enc: EncodedSignature<MlDsa65> = sig_raw[..]
        .try_into()
        .unwrap_or_else(|_| panic!("sig must be {} bytes, got {}", 3309, sig_raw.len()));

    let vk = VerifyingKey::<MlDsa65>::decode(&pk_enc);
    match Signature::<MlDsa65>::decode(&sig_enc) {
        None => println!("INVALID (signature failed to decode)"),
        Some(sig) if vk.verify_with_context(&msg, CTX, &sig) => println!("VALID"),
        Some(_) => println!("INVALID (decoded, but verification failed)"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("export") => export(),
        Some("verify") if args.len() == 5 => verify(&args[2], &args[3], &args[4]),
        _ => {
            eprintln!("usage: g2-mldsa export");
            eprintln!("       g2-mldsa verify <pk_hex> <msg_hex> <sig_hex>");
            std::process::exit(2);
        }
    }
}
