//! Feed tests F1-F4 and F8 from plan.md section 9.2.
//!
//! F8 is the one that constrains the whole design: it asserts the transaction
//! fits inside Solana's 1,232-byte packet and records the compute units a
//! Winternitz verification costs.

use {
    anchor_lang::{
        prelude::Pubkey, solana_program::instruction::Instruction, system_program,
        AccountDeserialize, AccountSerialize, InstructionData, ToAccountMetas,
    },
    litesvm::LiteSVM,
    permafrost::pq_core::{PriceUpdate, WOTS_KEY_LEN, WOTS_SIG_LEN},
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
    solana_winternitz::{hazmat::SecretKey, SigningError},
};

const TX_PACKET_LIMIT: usize = 1232;

// LiteSVM's genesis `Clock` has `unix_timestamp == 0`, and `update_price`
// rejects a `publish_ts` more than MAX_FUTURE_SKEW_SECS (30) ahead of the chain
// clock. So these tests use small timestamps: only the *relations* between them
// matter here (publish_ts strictly increasing, source_ts <= publish_ts).
// Staleness against a realistic clock needs clock control and is covered by the
// vault tests (V4), not here.
const T0_SOURCE: i64 = 5;
const T0_PUBLISH: i64 = 10;
const T1_SOURCE: i64 = 15;
const T1_PUBLISH: i64 = 20;

/// Fixed seeds keep every test run byte-identical.
const KEY_SEED: u64 = 0xA11C_E5EE_D000_0001;
const SALT_SEED: u64 = 0x5A17_5EED_0000_0002;

// ---------------------------------------------------------------------------
// Deterministic key positions
//
// This mirrors the publisher's rule from plan.md section 5.2: the key for a
// position is *derived* from a seed and the position, so there is no local
// counter that can drift out of step with the on-chain `seq`. Tests use a
// deterministic filler for reproducibility; production must use a real KDF
// over CSPRNG-derived material.
// ---------------------------------------------------------------------------
struct SplitMix64(u64);

impl SplitMix64 {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), SigningError> {
        for chunk in buf.chunks_mut(8) {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
}

/// The signing key authorised for `position`.
fn key_at(position: u64) -> SecretKey {
    let mut rng = SplitMix64(KEY_SEED ^ position);
    SecretKey::generate(|b| rng.fill(b)).expect("keygen")
}

fn key_bytes_at(position: u64) -> [u8; WOTS_KEY_LEN] {
    key_at(position).verifying_key().to_bytes()
}

struct Harness {
    svm: LiteSVM,
    payer: Keypair,
    program_id: Pubkey,
    feed: Pubkey,
}

fn setup() -> Harness {
    let program_id = permafrost::id();
    let publisher_id = [7u8; 32];
    let feed_id = [9u8; 32];
    let key0 = key_bytes_at(0);

    let mut svm = LiteSVM::new();
    let bytes = include_bytes!(concat!(
        env!("CARGO_TARGET_TMPDIR"),
        "/../deploy/permafrost.so"
    ));
    svm.add_program(program_id, bytes).unwrap();
    let payer = Keypair::new();
    svm.airdrop(&payer.pubkey(), 10_000_000_000).unwrap();

    let seed_hash = permafrost::pq_core::feed_seed_hash(&publisher_id, &feed_id, &key0);
    let feed =
        Pubkey::find_program_address(&[permafrost::constants::FEED_SEED, &seed_hash], &program_id)
            .0;

    let ix = Instruction::new_with_bytes(
        program_id,
        &permafrost::instruction::InitFeed {
            publisher_id,
            feed_id,
            key0,
        }
        .data(),
        permafrost::accounts::InitFeed {
            payer: payer.pubkey(),
            feed,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    send(&mut svm, &payer, &[ix]).expect("init_feed must succeed");

    Harness {
        svm,
        payer,
        program_id,
        feed,
    }
}

// `FailedTransactionMetadata` is LiteSVM's type and is ~200 bytes by its own
// definition. Boxing it here would push an unwrap into every call site to buy
// nothing: this is a test harness, not a hot path.
#[allow(clippy::result_large_err)]
fn send(
    svm: &mut LiteSVM,
    payer: &Keypair,
    ixs: &[Instruction],
) -> Result<litesvm::types::TransactionMetadata, litesvm::types::FailedTransactionMetadata> {
    let blockhash = svm.latest_blockhash();
    let msg = Message::new_with_blockhash(ixs, Some(&payer.pubkey()), &blockhash);
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[payer]).unwrap();
    svm.send_transaction(tx)
}

/// Build a correctly signed `update_price` instruction for `position`.
#[allow(clippy::too_many_arguments)]
fn signed_update(
    program_id: &Pubkey,
    feed: &Pubkey,
    position: u64,
    price: i64,
    expo: i32,
    liquidity_usd: u64,
    source_ts: i64,
    publish_ts: i64,
    sign_with: &SecretKey,
) -> Instruction {
    let next_key = key_bytes_at(position + 1);
    let program_id_bytes = program_id.to_bytes();
    let feed_bytes = feed.to_bytes();
    let digest = PriceUpdate {
        program_id: &program_id_bytes,
        feed: &feed_bytes,
        seq: position,
        price,
        expo,
        liquidity_usd,
        source_ts,
        publish_ts,
        next_key: &next_key,
    }
    .digest();

    let mut rng = SplitMix64(SALT_SEED ^ position);
    let sig = sign_with
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign");
    let signature: [u8; WOTS_SIG_LEN] = sig.to_bytes();

    Instruction::new_with_bytes(
        *program_id,
        &permafrost::instruction::UpdatePrice {
            seq: position,
            price,
            expo,
            liquidity_usd,
            source_ts,
            publish_ts,
            next_key,
            signature,
        }
        .data(),
        permafrost::accounts::UpdatePrice { feed: *feed }.to_account_metas(None),
    )
}

/// Assert a transaction failed with a specific Anchor error.
///
/// `is_err()` alone is not enough: an earlier f2/f3/f4 run "passed" while
/// actually failing on `FuturePrice`, which would have hidden a broken
/// signature check. Matching the error name in the program logs keeps each test
/// honest about what it proves, without pulling in another solana crate just
/// for the error type.
fn assert_failed_with(
    result: Result<litesvm::types::TransactionMetadata, litesvm::types::FailedTransactionMetadata>,
    expected: &str,
) {
    match result {
        Ok(_) => panic!("expected failure with {expected}, but the transaction succeeded"),
        Err(e) => {
            let needle = format!("Error Code: {expected}");
            assert!(
                e.meta.logs.iter().any(|l| l.contains(&needle)),
                "expected {expected}, got logs:\n{}",
                e.meta.logs.join("\n")
            );
        }
    }
}

fn read_feed(svm: &LiteSVM, feed: &Pubkey) -> permafrost::state::Feed {
    let acct = svm.get_account(feed).expect("feed exists");
    permafrost::state::Feed::try_deserialize(&mut acct.data.as_slice()).expect("decode feed")
}

// ---------------------------------------------------------------------------
// F1: happy path - two consecutive updates, key rotating each time.
// ---------------------------------------------------------------------------
#[test]
fn f1_two_consecutive_updates_rotate_the_key() {
    let mut h = setup();

    let before = read_feed(&h.svm, &h.feed);
    assert_eq!(before.seq, 0);
    assert_eq!(before.current_key, key_bytes_at(0));

    let ix = signed_update(
        &h.program_id,
        &h.feed,
        0,
        18723,
        -2,
        1_250_000,
        T0_SOURCE,
        T0_PUBLISH,
        &key_at(0),
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("update at seq 0 must succeed");

    let after0 = read_feed(&h.svm, &h.feed);
    assert_eq!(after0.seq, 1, "seq advances");
    assert_eq!(after0.price, 18723);
    assert_eq!(after0.expo, -2);
    assert_eq!(after0.liquidity_usd, 1_250_000);
    assert_eq!(after0.publish_ts, T0_PUBLISH);
    assert_eq!(
        after0.current_key,
        key_bytes_at(1),
        "the accepted signature committed to position 1's key"
    );

    let ix = signed_update(
        &h.program_id,
        &h.feed,
        1,
        18800,
        -2,
        1_250_000,
        T1_SOURCE,
        T1_PUBLISH,
        &key_at(1),
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("update at seq 1 must succeed");

    let after1 = read_feed(&h.svm, &h.feed);
    assert_eq!(after1.seq, 2);
    assert_eq!(after1.price, 18800);
    assert_eq!(after1.current_key, key_bytes_at(2));
}

// ---------------------------------------------------------------------------
// F2: a signature over different values must not be accepted.
// ---------------------------------------------------------------------------
#[test]
fn f2_signature_over_a_different_price_is_rejected() {
    let mut h = setup();

    // Sign one price, then submit a different one with that signature.
    let honest = signed_update(
        &h.program_id,
        &h.feed,
        0,
        18723,
        -2,
        0,
        T0_SOURCE,
        T0_PUBLISH,
        &key_at(0),
    );
    let mut tampered_data = honest.data.clone();
    // `price` sits right after the 8-byte discriminator and the 8-byte seq.
    tampered_data[16..24].copy_from_slice(&999_999i64.to_le_bytes());
    let tampered = Instruction::new_with_bytes(
        h.program_id,
        &tampered_data,
        permafrost::accounts::UpdatePrice { feed: h.feed }.to_account_metas(None),
    );

    // The payload no longer matches the digest the publisher signed.
    assert_failed_with(send(&mut h.svm, &h.payer, &[tampered]), "InvalidSignature");
    assert_eq!(read_feed(&h.svm, &h.feed).seq, 0, "feed must not advance");
}

// ---------------------------------------------------------------------------
// F3: replaying a spent position must fail on `seq`.
// ---------------------------------------------------------------------------
#[test]
fn f3_replaying_a_spent_position_is_rejected() {
    let mut h = setup();

    let first = signed_update(
        &h.program_id,
        &h.feed,
        0,
        18723,
        -2,
        0,
        T0_SOURCE,
        T0_PUBLISH,
        &key_at(0),
    );
    send(&mut h.svm, &h.payer, std::slice::from_ref(&first)).expect("first update succeeds");
    assert_eq!(read_feed(&h.svm, &h.feed).seq, 1);

    h.svm.expire_blockhash();
    // Position 0 is spent, so the replay is refused on `seq` before any
    // signature work happens.
    assert_failed_with(send(&mut h.svm, &h.payer, &[first]), "InvalidSeq");
    assert_eq!(read_feed(&h.svm, &h.feed).seq, 1);
}

// ---------------------------------------------------------------------------
// F4: key reuse. A signature made with a spent key, correctly formed for the
// new position, must still fail - this is the property that makes a one-time
// scheme safe to use repeatedly.
// ---------------------------------------------------------------------------
#[test]
fn f4_spent_key_cannot_sign_the_next_position() {
    let mut h = setup();

    let first = signed_update(
        &h.program_id,
        &h.feed,
        0,
        18723,
        -2,
        0,
        T0_SOURCE,
        T0_PUBLISH,
        &key_at(0),
    );
    send(&mut h.svm, &h.payer, &[first]).expect("first update succeeds");

    // Correct position and payload, but signed by position 0's key, which the
    // feed has already rotated away from.
    let forged = signed_update(
        &h.program_id,
        &h.feed,
        1,
        18800,
        -2,
        0,
        T1_SOURCE,
        T1_PUBLISH,
        &key_at(0),
    );
    // Correct position, correct payload shape, but signed by a dead key.
    assert_failed_with(send(&mut h.svm, &h.payer, &[forged]), "InvalidSignature");
    assert_eq!(read_feed(&h.svm, &h.feed).seq, 1);
}

// ---------------------------------------------------------------------------
// F8: the measurement that governs the architecture.
// ---------------------------------------------------------------------------
#[test]
fn f8_measure_compute_units_and_transaction_size() {
    let mut h = setup();

    let ix = signed_update(
        &h.program_id,
        &h.feed,
        0,
        18723,
        -2,
        1_250_000,
        T0_SOURCE,
        T0_PUBLISH,
        &key_at(0),
    );
    let instruction_data_len = ix.data.len();

    let blockhash = h.svm.latest_blockhash();
    let msg = Message::new_with_blockhash(&[ix], Some(&h.payer.pubkey()), &blockhash);
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[&h.payer]).unwrap();
    let wire_len = bincode::serialize(&tx).unwrap().len();

    let meta = h.svm.send_transaction(tx).expect("update must succeed");

    println!("\n=== F8 measurements: update_price ===");
    println!("instruction data   : {instruction_data_len} bytes");
    println!("transaction wire   : {wire_len} / {TX_PACKET_LIMIT} bytes");
    println!(
        "headroom           : {} bytes",
        TX_PACKET_LIMIT as i64 - wire_len as i64
    );
    println!("compute units      : {}", meta.compute_units_consumed);
    println!("=====================================\n");

    assert!(
        wire_len <= TX_PACKET_LIMIT,
        "update_price transaction is {wire_len} bytes, over the {TX_PACKET_LIMIT}-byte packet limit"
    );
    assert!(
        meta.compute_units_consumed < 200_000,
        "update_price used {} CU, over one instruction's default budget",
        meta.compute_units_consumed
    );
}

#[test]
fn f9_the_last_key_position_refuses_to_wrap_rather_than_reusing_a_key() {
    let mut h = setup();
    let last = u64::MAX;

    // No sequence of instructions can walk a feed to u64::MAX, so the state is
    // written directly. The alternative is leaving the branch untested, and
    // this is the one branch whose failure would mean two signatures at one
    // Winternitz position -- which lets anyone forge a third.
    let mut data = Vec::new();
    permafrost::Feed {
        publisher_id: [7u8; 32],
        feed_id: [9u8; 32],
        current_key: key_bytes_at(last),
        seq: last,
        price: 1,
        expo: -6,
        liquidity_usd: 0,
        source_ts: T0_SOURCE,
        publish_ts: T0_PUBLISH,
        last_update_slot: 0,
        bump: 0,
    }
    .try_serialize(&mut data)
    .expect("serialize a feed at the last position");
    let mut account = h.svm.get_account(&h.feed).expect("feed account exists");
    account.data = data;
    h.svm
        .set_account(h.feed, account)
        .expect("write the feed at the last position");

    // A genuinely valid signature at that position, built inline because
    // `signed_update` derives `position + 1` and would overflow doing it. Only
    // the increment may stop this update; if anything else does, the test is
    // not exercising what it claims.
    let next_key = key_bytes_at(0);
    let program_id_bytes = h.program_id.to_bytes();
    let feed_bytes = h.feed.to_bytes();
    let digest = PriceUpdate {
        program_id: &program_id_bytes,
        feed: &feed_bytes,
        seq: last,
        price: 2,
        expo: -6,
        liquidity_usd: 0,
        source_ts: T1_SOURCE,
        publish_ts: T1_PUBLISH,
        next_key: &next_key,
    }
    .digest();
    let mut rng = SplitMix64(SALT_SEED ^ last);
    let signature: [u8; WOTS_SIG_LEN] = key_at(last)
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign at the last position")
        .to_bytes();
    let ix = Instruction::new_with_bytes(
        h.program_id,
        &permafrost::instruction::UpdatePrice {
            seq: last,
            price: 2,
            expo: -6,
            liquidity_usd: 0,
            source_ts: T1_SOURCE,
            publish_ts: T1_PUBLISH,
            next_key,
            signature,
        }
        .data(),
        permafrost::accounts::UpdatePrice { feed: h.feed }.to_account_metas(None),
    );

    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "MathOverflow");

    // Refused, and nothing applied: the position still holds its own key, so
    // the feed is stuck rather than reusable.
    let after = permafrost::Feed::try_deserialize(
        &mut h.svm.get_account(&h.feed).expect("feed").data.as_slice(),
    )
    .expect("deserialize");
    assert_eq!(after.seq, last, "the position must not have moved");
    assert_eq!(
        after.price, 1,
        "the refused update must not have been applied"
    );
    assert_eq!(
        after.current_key,
        key_bytes_at(last),
        "the key for the last position must not have been rotated away"
    );
}
