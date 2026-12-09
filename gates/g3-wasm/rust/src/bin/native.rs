//! Native half of gate G3: produce the reference vectors, and verify whatever
//! the browser produced.

use g3_wots_wasm::sign_withdraw_sol;
use pq_core::{DIGEST_LEN, SEED_LEN, WOTS_KEY_LEN, WOTS_SIG_LEN};
use solana_winternitz::{Signature, VerifyingKey};

/// Fixed so the vectors are reproducible. Not a real key.
const SEED: [u8; SEED_LEN] = *b"permafrost-g3-wots--seed-32byte!";
const DOMAIN: [u8; 32] = *b"permafrost-g3-vault-domain-32b!!";
const PROGRAM_ID: [u8; 32] = *b"permafrost-g3-program-id-32byte!";
const VAULT: [u8; 32] = *b"permafrost-g3-vault-addr-32byte!";
const DESTINATION: [u8; 32] = *b"permafrost-g3-destination-32byt!";
const SEQ: u64 = 3;
const AMOUNT: u64 = 2_500_000_000;

fn export() {
    let s = sign_withdraw_sol(
        &SEED,
        &DOMAIN,
        &PROGRAM_ID,
        &VAULT,
        SEQ,
        AMOUNT,
        &DESTINATION,
    )
    .expect("native signing must succeed");

    // Self-check first: a vector that fails natively would make a WASM
    // mismatch impossible to interpret.
    VerifyingKey::from_bytes(&s.verifying_key)
        .verify(&s.digest, &Signature::from_bytes(&s.signature))
        .expect("native signature must verify natively");

    println!("{{");
    println!("  \"seed\": \"{}\",", hex::encode(SEED));
    println!("  \"domain\": \"{}\",", hex::encode(DOMAIN));
    println!("  \"program_id\": \"{}\",", hex::encode(PROGRAM_ID));
    println!("  \"vault\": \"{}\",", hex::encode(VAULT));
    println!("  \"destination\": \"{}\",", hex::encode(DESTINATION));
    println!("  \"seq\": \"{SEQ}\",");
    println!("  \"amount\": \"{AMOUNT}\",");
    println!("  \"verifying_key\": \"{}\",", hex::encode(s.verifying_key));
    println!("  \"next_key\": \"{}\",", hex::encode(s.next_key));
    println!("  \"digest\": \"{}\",", hex::encode(s.digest));
    println!("  \"signature\": \"{}\",", hex::encode(s.signature));
    println!("  \"message\": \"{}\",", hex::encode(s.message));
    println!("  \"trial\": {}", s.trial);
    println!("}}");
}

/// Verify a signature produced elsewhere — the point of the gate.
fn verify(vk_hex: &str, digest_hex: &str, sig_hex: &str) {
    let vk: [u8; WOTS_KEY_LEN] = match hex::decode(vk_hex).map(TryInto::try_into) {
        Ok(Ok(v)) => v,
        _ => {
            println!("INVALID (verifying key must be {WOTS_KEY_LEN} bytes of hex)");
            return;
        }
    };
    let digest: [u8; DIGEST_LEN] = match hex::decode(digest_hex).map(TryInto::try_into) {
        Ok(Ok(d)) => d,
        _ => {
            println!("INVALID (digest must be {DIGEST_LEN} bytes of hex)");
            return;
        }
    };
    let sig: [u8; WOTS_SIG_LEN] = match hex::decode(sig_hex).map(TryInto::try_into) {
        Ok(Ok(s)) => s,
        _ => {
            println!("INVALID (signature must be {WOTS_SIG_LEN} bytes of hex)");
            return;
        }
    };

    match VerifyingKey::from_bytes(&vk).verify(&digest, &Signature::from_bytes(&sig)) {
        Ok(()) => println!("VALID"),
        Err(e) => println!("INVALID ({e:?})"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("export") => export(),
        Some("verify") if args.len() == 5 => verify(&args[2], &args[3], &args[4]),
        _ => {
            eprintln!("usage: g3-native export");
            eprintln!("       g3-native verify <verifying_key_hex> <digest_hex> <signature_hex>");
            std::process::exit(2);
        }
    }
}
