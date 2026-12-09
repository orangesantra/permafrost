//! Frozen vectors shared with the other two implementations of these layouts.
//!
//! `gates/g2-mldsa` proved that Rust and `@noble/post-quantum` agree on
//! ML-DSA-65 and on `publisher_id`. That gate needs `ml-dsa` and node, so it
//! lives outside the workspace and does not run in `cargo test`. These tests
//! pin the same values here, where every build sees them: if the canonical
//! encoding or the id derivation ever shifts, this fails immediately rather
//! than at the moment a browser rejects a live attestation.

use pq_core::{publisher_id, PriceUpdate, PRICE_MSG_LEN, WOTS_KEY_LEN};

/// The ML-DSA-65 verifying key from seed `permafrost-g2-mldsa-seed-32byte!`,
/// as produced by `ml-dsa` 0.1.2 and reproduced by noble from the same seed.
const G2_PUBKEY: &[u8; 1952] = include_bytes!("fixtures/g2-mldsa65-pubkey.bin");

const FEED_ID_SOL_USD: &str = "7dd64364c452d86f05a7dbc046e23076500e41c1ac27c327716bbb266dac93ed";

const G2_PUBLISHER_ID: &str = "fc494a05b16391ca13e586c3a435669169903050d4174201e494a2e775c4c4c2";

/// Byte-for-byte what `gates/g2-mldsa` signs, and what noble verified.
const G2_PRICE_MSG: &str = concat!(
    "5045524d4146524f53543a50524943453a763100000000000000000000000000",
    "b28942fc9096f744811e7fc6fa8744d4a0552ef9b25c4d95484845d4b85e3320",
    "dc74e0c5aa61381fa0fc14c11b9e300a2e0af2e3a6f82ae4cdff91586400c527",
    "0700000000000000697ee10700000000faffffff87d6120000000000",
    "80663769000000009e66376900000000",
    "dc444d4a83d83361f35b4adf6e1d611cbe30b2c52c15c6ac4e8d2b2b4b66d45e",
    "b7df13c2340b76be11",
);

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Same deterministic filler as the gate, so the message can be rebuilt here.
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

#[test]
fn i1_publisher_id_matches_the_cross_language_vector() {
    assert_eq!(to_hex(&publisher_id(G2_PUBKEY)), G2_PUBLISHER_ID);
}

#[test]
fn i2_publisher_id_is_sensitive_to_every_key_byte() {
    // A fingerprint that ignored part of the key would let a publisher swap in
    // a different attestation key under the same id.
    let mut tweaked = *G2_PUBKEY;
    for i in [0usize, 1, 975, 1950, 1951] {
        let original = tweaked[i];
        tweaked[i] ^= 0x01;
        assert_ne!(
            to_hex(&publisher_id(&tweaked)),
            G2_PUBLISHER_ID,
            "flipping byte {i} left publisher_id unchanged"
        );
        tweaked[i] = original;
    }
}

#[test]
fn i3_price_update_encoding_is_frozen() {
    // The deployed program's address. A different program must produce a
    // different signed message, so it is part of the vector.
    let program_id: [u8; 32] = [
        0xb2, 0x89, 0x42, 0xfc, 0x90, 0x96, 0xf7, 0x44, 0x81, 0x1e, 0x7f, 0xc6, 0xfa, 0x87, 0x44,
        0xd4, 0xa0, 0x55, 0x2e, 0xf9, 0xb2, 0x5c, 0x4d, 0x95, 0x48, 0x48, 0x45, 0xd4, 0xb8, 0x5e,
        0x33, 0x20,
    ];
    let feed: [u8; 32] = filler(1);
    let next_key: [u8; WOTS_KEY_LEN] = filler(2);
    let msg = PriceUpdate {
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
    .canonical_bytes();

    assert_eq!(msg.len(), PRICE_MSG_LEN);
    assert_eq!(to_hex(&msg), G2_PRICE_MSG);
}

#[test]
fn i4_feed_id_is_stable_and_domain_separated() {
    use pq_core::{feed_id_from_label, feed_seed_hash, publisher_id, WOTS_KEY_LEN};

    let sol = feed_id_from_label("SOL/USD");
    // Frozen: scripts/init-feeds derives the feed address from this, so a
    // change here orphans every existing feed account.
    assert_eq!(to_hex(&sol), FEED_ID_SOL_USD);

    // Deterministic, and sensitive to the label.
    assert_eq!(sol, feed_id_from_label("SOL/USD"));
    assert_ne!(sol, feed_id_from_label("SOL/USDC"));
    assert_ne!(sol, feed_id_from_label("sol/usd"));
    assert_ne!(sol, feed_id_from_label(""));

    // Three functions in this crate map bytes to 32 bytes through Keccak. They
    // must not collide, or an id could be forged from the wrong preimage.
    let as_32: [u8; 32] = sol;
    assert_ne!(to_hex(&publisher_id(b"SOL/USD")), to_hex(&sol));
    assert_ne!(
        to_hex(&feed_seed_hash(&as_32, &as_32, &[0u8; WOTS_KEY_LEN])),
        to_hex(&sol)
    );
}
