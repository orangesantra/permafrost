//! Vault tests V1-V10 from plan.md §9.3.
//!
//! V10 is the one that constrains the design: `withdraw_pq` carries an 849-byte
//! signature *and* a destination account, so it is the tightest transaction in
//! the program. If it did not fit, the fallback was a buffer-PDA two-step, and
//! that is better discovered now than in December.

// `FailedTransactionMetadata` is LiteSVM's own type and ~200 bytes by its
// definition; boxing it would push an unwrap into every assertion to buy
// nothing in a test harness. The signing helpers genuinely take the full set of
// fields a signed message covers, and collapsing them into a struct would hide
// which ones the test is varying -- which is the point of most of these tests.
#![allow(clippy::result_large_err, clippy::too_many_arguments)]

use {
    anchor_lang::{
        prelude::Pubkey, solana_program::instruction::Instruction, system_program,
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    litesvm::LiteSVM,
    permafrost::pq_core::{
        usd_e6_for_lamports, vault_seed_hash, VaultAction, VaultActionKind, WOTS_KEY_LEN,
        WOTS_SIG_LEN,
    },
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
    solana_winternitz::{hazmat::SecretKey, SigningError},
};

const TX_PACKET_LIMIT: usize = 1232;
const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

/// $100/day, USD x 1e6.
const DAILY_LIMIT: u64 = 100_000_000;
/// The feed is seeded with $62.22, the price actually published to devnet.
const PRICE: i64 = 6222;
const EXPO: i32 = -2;
/// Feed timestamps. LiteSVM genesis clock is 0, so these stay small and only
/// their relations matter; V4 moves the clock explicitly.
const FEED_SOURCE_TS: i64 = 5;
const FEED_PUBLISH_TS: i64 = 10;
/// Fixed so every run is byte-identical.
const SALT_SEED: u64 = 0x5A17_5EED_0000_0003;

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

/// Key for a vault position, derived from the position alone — the publisher's
/// rule, so there is no counter to drift out of step with the on-chain `seq`.
fn vault_key_at(position: u64) -> SecretKey {
    let mut rng = SplitMix64(0xBEEF_0000_0000_0001 ^ position);
    SecretKey::generate(|b| rng.fill(b)).expect("keygen")
}

fn vault_key_bytes_at(position: u64) -> [u8; WOTS_KEY_LEN] {
    vault_key_at(position).verifying_key().to_bytes()
}

fn feed_key_at(position: u64) -> SecretKey {
    let mut rng = SplitMix64(0xFEED_0000_0000_0001 ^ position);
    SecretKey::generate(|b| rng.fill(b)).expect("keygen")
}

struct Harness {
    svm: LiteSVM,
    payer: Keypair,
    owner: Keypair,
    program_id: Pubkey,
    feed: Pubkey,
    vault: Pubkey,
}

fn load_program(svm: &mut LiteSVM, program_id: Pubkey) {
    let bytes = include_bytes!(concat!(
        env!("CARGO_TARGET_TMPDIR"),
        "/../deploy/permafrost.so"
    ));
    svm.add_program(program_id, bytes)
        .expect("loading permafrost.so; run `anchor build` first");
}

/// A feed carrying a live price, plus a Hybrid vault pointing at it.
/// Whether `setup` publishes a price before opening the vault.
///
/// `init_feed` leaves `price` and `publish_ts` at zero. A vault opened against
/// such a feed is the "initialised but never updated" case from
/// `docs/threat-model.md`, and it needs its own harness because every other
/// test wants a feed the cap can actually price against.
enum FirstPrice {
    Published,
    Never,
}

fn setup() -> Harness {
    setup_with(FirstPrice::Published)
}

fn setup_with(first_price: FirstPrice) -> Harness {
    let program_id = permafrost::id();
    let mut svm = LiteSVM::new();
    load_program(&mut svm, program_id);

    let payer = Keypair::new();
    let owner = Keypair::new();
    svm.airdrop(&payer.pubkey(), 100 * LAMPORTS_PER_SOL)
        .unwrap();
    svm.airdrop(&owner.pubkey(), LAMPORTS_PER_SOL).unwrap();

    // --- feed, with one price published so the cap has something to price against
    let publisher_id = [7u8; 32];
    let feed_id = [9u8; 32];
    let feed_key0 = feed_key_at(0).verifying_key().to_bytes();
    let feed = Pubkey::find_program_address(
        &[
            b"feed",
            &permafrost::pq_core::feed_seed_hash(&publisher_id, &feed_id, &feed_key0),
        ],
        &program_id,
    )
    .0;
    send(
        &mut svm,
        &payer,
        &[Instruction::new_with_bytes(
            program_id,
            &permafrost::instruction::InitFeed {
                publisher_id,
                feed_id,
                key0: feed_key0,
            }
            .data(),
            permafrost::accounts::InitFeed {
                payer: payer.pubkey(),
                feed,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        )],
    )
    .expect("init_feed");
    if matches!(first_price, FirstPrice::Published) {
        publish_price(
            &mut svm,
            &payer,
            program_id,
            &feed,
            0,
            PRICE,
            EXPO,
            FEED_PUBLISH_TS,
        );
    }

    // --- vault
    let vault_key0 = vault_key_bytes_at(0);
    let vault = Pubkey::find_program_address(
        &[
            b"vault",
            &vault_seed_hash(
                &vault_key0,
                &owner.pubkey().to_bytes(),
                &feed.to_bytes(),
                DAILY_LIMIT,
            ),
        ],
        &program_id,
    )
    .0;
    send(
        &mut svm,
        &payer,
        &[Instruction::new_with_bytes(
            program_id,
            &permafrost::instruction::OpenVault {
                key0: vault_key0,
                owner_ed25519: owner.pubkey(),
                daily_limit_usd_e6: DAILY_LIMIT,
            }
            .data(),
            permafrost::accounts::OpenVault {
                payer: payer.pubkey(),
                vault,
                feed,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        )],
    )
    .expect("open_vault");

    Harness {
        svm,
        payer,
        owner,
        program_id,
        feed,
        vault,
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_price(
    svm: &mut LiteSVM,
    payer: &Keypair,
    program_id: Pubkey,
    feed: &Pubkey,
    position: u64,
    price: i64,
    expo: i32,
    publish_ts: i64,
) {
    let next_key = feed_key_at(position + 1).verifying_key().to_bytes();
    let digest = permafrost::pq_core::PriceUpdate {
        program_id: &program_id.to_bytes(),
        feed: &feed.to_bytes(),
        seq: position,
        price,
        expo,
        liquidity_usd: 0,
        source_ts: FEED_SOURCE_TS.min(publish_ts),
        publish_ts,
        next_key: &next_key,
    }
    .digest();
    let mut rng = SplitMix64(SALT_SEED ^ position);
    let sig = feed_key_at(position)
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign price");
    send(
        svm,
        payer,
        &[Instruction::new_with_bytes(
            program_id,
            &permafrost::instruction::UpdatePrice {
                seq: position,
                price,
                expo,
                liquidity_usd: 0,
                source_ts: FEED_SOURCE_TS.min(publish_ts),
                publish_ts,
                next_key,
                signature: sig.to_bytes(),
            }
            .data(),
            permafrost::accounts::UpdatePrice { feed: *feed }.to_account_metas(None),
        )],
    )
    .expect("update_price");
}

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

fn send_signed(
    svm: &mut LiteSVM,
    payer: &Keypair,
    extra: &Keypair,
    ixs: &[Instruction],
) -> Result<litesvm::types::TransactionMetadata, litesvm::types::FailedTransactionMetadata> {
    let blockhash = svm.latest_blockhash();
    let msg = Message::new_with_blockhash(ixs, Some(&payer.pubkey()), &blockhash);
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[payer, extra]).unwrap();
    svm.send_transaction(tx)
}

/// Assert a transaction failed with a *specific* Anchor error.
///
/// `is_err()` alone is not enough: an early vault run "passed" V6 while
/// actually failing on `NotOwner`, which would have hidden a broken lockdown.
fn assert_failed_with<T: std::fmt::Debug>(
    result: Result<T, litesvm::types::FailedTransactionMetadata>,
    error_name: &str,
) {
    let needle = format!("Error Code: {error_name}");
    match result {
        Ok(ok) => panic!("expected {error_name}, but the transaction succeeded: {ok:?}"),
        Err(failed) => {
            let logs = failed.meta.logs.join("\n");
            assert!(
                logs.contains(&needle),
                "expected {error_name}, got:\n{logs}\nerr: {:?}",
                failed.err
            );
        }
    }
}

fn read_vault(svm: &LiteSVM, vault: &Pubkey) -> permafrost::state::Vault {
    let account = svm.get_account(vault).expect("vault exists");
    permafrost::state::Vault::try_deserialize(&mut account.data.as_slice()).expect("decode vault")
}

/// Build a signed `withdraw_pq` instruction for `position`.
fn signed_withdraw_pq(
    program_id: &Pubkey,
    vault: &Pubkey,
    position: u64,
    amount: u64,
    destination: &Pubkey,
    sign_with: &SecretKey,
    next_key: [u8; WOTS_KEY_LEN],
    message_amount: u64,
    message_destination: &Pubkey,
) -> Instruction {
    let digest = VaultAction {
        program_id: &program_id.to_bytes(),
        vault: &vault.to_bytes(),
        seq: position,
        action: VaultActionKind::WithdrawSol,
        amount: message_amount,
        destination: &message_destination.to_bytes(),
        next_key: &next_key,
    }
    .digest();
    let mut rng = SplitMix64(SALT_SEED ^ position ^ 0xAA);
    let signature: [u8; WOTS_SIG_LEN] = sign_with
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign vault action")
        .to_bytes();
    Instruction::new_with_bytes(
        *program_id,
        &permafrost::instruction::WithdrawPq {
            seq: position,
            amount,
            next_key,
            signature,
        }
        .data(),
        permafrost::accounts::WithdrawPq {
            vault: *vault,
            destination: *destination,
        }
        .to_account_metas(None),
    )
}

fn signed_lockdown(
    program_id: &Pubkey,
    vault: &Pubkey,
    position: u64,
    sign_with: &SecretKey,
    next_key: [u8; WOTS_KEY_LEN],
) -> Instruction {
    let digest = VaultAction {
        program_id: &program_id.to_bytes(),
        vault: &vault.to_bytes(),
        seq: position,
        action: VaultActionKind::Lockdown,
        amount: 0,
        destination: &[0u8; 32],
        next_key: &next_key,
    }
    .digest();
    let mut rng = SplitMix64(SALT_SEED ^ position ^ 0xBB);
    let signature: [u8; WOTS_SIG_LEN] = sign_with
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign lockdown")
        .to_bytes();
    Instruction::new_with_bytes(
        *program_id,
        &permafrost::instruction::Lockdown {
            seq: position,
            next_key,
            signature,
        }
        .data(),
        permafrost::accounts::Lockdown { vault: *vault }.to_account_metas(None),
    )
}

fn deposit(h: &mut Harness, amount: u64) {
    let ix = Instruction::new_with_bytes(
        h.program_id,
        &permafrost::instruction::Deposit { amount }.data(),
        permafrost::accounts::Deposit {
            depositor: h.payer.pubkey(),
            vault: h.vault,
            system_program: system_program::ID,
        }
        .to_account_metas(None),
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("deposit");
}

/// Takes the fields rather than `&Harness`: borrowing the whole struct here
/// would conflict with the `&mut h.svm` in the same call.
fn withdraw_ed25519_ix(
    program_id: Pubkey,
    owner: Pubkey,
    vault: Pubkey,
    feed: Pubkey,
    amount: u64,
) -> Instruction {
    Instruction::new_with_bytes(
        program_id,
        &permafrost::instruction::WithdrawEd25519 { amount }.data(),
        permafrost::accounts::WithdrawEd25519 {
            owner,
            vault,
            feed,
            destination: owner,
        }
        .to_account_metas(None),
    )
}

// ---------------------------------------------------------------------------
// V1 — happy path
// ---------------------------------------------------------------------------

#[test]
fn v1_open_deposit_withdraw_pq_rotates_the_key() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);

    let before = read_vault(&h.svm, &h.vault);
    assert_eq!(before.seq, 0);
    assert_eq!(before.current_key, vault_key_bytes_at(0));
    assert_eq!(before.mode, permafrost::state::VaultMode::Hybrid);

    let destination = Pubkey::new_unique();
    let amount = 2 * LAMPORTS_PER_SOL;
    let next_key = vault_key_bytes_at(1);
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        amount,
        &destination,
        &vault_key_at(0),
        next_key,
        amount,
        &destination,
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("withdraw_pq");

    let after = read_vault(&h.svm, &h.vault);
    assert_eq!(after.seq, 1, "seq must advance");
    assert_eq!(
        after.current_key, next_key,
        "the key must rotate to the one inside the signed message"
    );
    assert_eq!(
        h.svm.get_account(&destination).unwrap().lamports,
        amount,
        "the destination must receive exactly the signed amount"
    );
}

#[test]
fn v1_a_spent_position_cannot_be_replayed() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    let amount = LAMPORTS_PER_SOL;
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        amount,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        amount,
        &destination,
    );
    send(&mut h.svm, &h.payer, std::slice::from_ref(&ix)).expect("first withdrawal");
    h.svm.expire_blockhash();
    // Refused on `seq` before any signature work, so a replay costs nothing.
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "InvalidSeq");
}

// ---------------------------------------------------------------------------
// V2 — the signature must bind amount and destination
// ---------------------------------------------------------------------------

#[test]
fn v2_a_signature_over_a_different_amount_is_rejected() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    // Signed for 1 SOL, submitted for 5. Without this binding a relayer could
    // inflate any withdrawal it was asked to forward.
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        5 * LAMPORTS_PER_SOL,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        LAMPORTS_PER_SOL,
        &destination,
    );
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "InvalidSignature");
    assert_eq!(
        read_vault(&h.svm, &h.vault).seq,
        0,
        "a rejected attempt must not spend the position"
    );
}

#[test]
fn v2_a_signature_over_a_different_destination_is_rejected() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let signed_for = Pubkey::new_unique();
    let attacker = Pubkey::new_unique();
    let amount = LAMPORTS_PER_SOL;
    // The relayer swaps in its own address. This is the attack the destination
    // binding exists for.
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        amount,
        &attacker,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        amount,
        &signed_for,
    );
    // Reported as `InvalidSignature`, not `WrongDestination`: the destination
    // is bound by being part of the signed digest, so substituting an address
    // makes verification fail rather than tripping a separate check.
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "InvalidSignature");
    assert!(h.svm.get_account(&attacker).is_none_or(|a| a.lamports == 0));
}

#[test]
fn v2_a_key_from_another_position_cannot_sign() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    let amount = LAMPORTS_PER_SOL;
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        amount,
        &destination,
        &vault_key_at(7), // wrong position
        vault_key_bytes_at(1),
        amount,
        &destination,
    );
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "InvalidSignature");
}

// ---------------------------------------------------------------------------
// V3 — the daily USD cap
// ---------------------------------------------------------------------------

#[test]
fn v3_within_the_limit_succeeds_and_over_it_is_refused() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);

    // 1 SOL at $62.22 is $62.22 of a $100 allowance.
    let one_sol_usd = usd_e6_for_lamports(LAMPORTS_PER_SOL, PRICE, EXPO).unwrap();
    assert_eq!(one_sol_usd, 62_220_000);

    send_signed(
        &mut h.svm,
        &h.payer,
        &h.owner,
        &[withdraw_ed25519_ix(
            h.program_id,
            h.owner.pubkey(),
            h.vault,
            h.feed,
            LAMPORTS_PER_SOL,
        )],
    )
    .expect("first withdrawal inside the cap");
    let v = read_vault(&h.svm, &h.vault);
    assert_eq!(v.spent_usd_e6, one_sol_usd);

    // A second 1 SOL would be $124.44 total, over the $100 cap.
    h.svm.expire_blockhash();
    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                h.feed,
                LAMPORTS_PER_SOL,
            )],
        ),
        "DailyLimitExceeded",
    );
    assert_eq!(
        read_vault(&h.svm, &h.vault).spent_usd_e6,
        one_sol_usd,
        "a refused withdrawal must not charge the allowance"
    );

    // But the remaining headroom is still spendable.
    h.svm.expire_blockhash();
    let headroom_lamports = LAMPORTS_PER_SOL / 2; // ~$31.11
    send_signed(
        &mut h.svm,
        &h.payer,
        &h.owner,
        &[withdraw_ed25519_ix(
            h.program_id,
            h.owner.pubkey(),
            h.vault,
            h.feed,
            headroom_lamports,
        )],
    )
    .expect("a smaller withdrawal fits in the remaining allowance");
}

#[test]
fn v3_the_window_resets_on_the_next_day() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    send_signed(
        &mut h.svm,
        &h.payer,
        &h.owner,
        &[withdraw_ed25519_ix(
            h.program_id,
            h.owner.pubkey(),
            h.vault,
            h.feed,
            LAMPORTS_PER_SOL,
        )],
    )
    .expect("day one withdrawal");
    assert!(read_vault(&h.svm, &h.vault).spent_usd_e6 > 0);

    // Move the chain clock a day forward, and republish so the feed is fresh
    // at the new time — a reset window is no use with a stale price.
    let mut clock = h
        .svm
        .get_sysvar::<anchor_lang::solana_program::clock::Clock>();
    clock.unix_timestamp = 86_400 + 100;
    h.svm.set_sysvar(&clock);
    publish_price(
        &mut h.svm,
        &h.payer,
        h.program_id,
        &h.feed,
        1,
        PRICE,
        EXPO,
        clock.unix_timestamp - 5,
    );

    // Byte-identical to the day-one withdrawal, so without a fresh blockhash
    // LiteSVM rejects it as AlreadyProcessed instead of running it.
    h.svm.expire_blockhash();
    send_signed(
        &mut h.svm,
        &h.payer,
        &h.owner,
        &[withdraw_ed25519_ix(
            h.program_id,
            h.owner.pubkey(),
            h.vault,
            h.feed,
            LAMPORTS_PER_SOL,
        )],
    )
    .expect("the new day's allowance is available");
    let v = read_vault(&h.svm, &h.vault);
    assert_eq!(v.window_day, 1, "the window must roll to the new day");
    assert_eq!(
        v.spent_usd_e6,
        usd_e6_for_lamports(LAMPORTS_PER_SOL, PRICE, EXPO).unwrap(),
        "the new window starts from this withdrawal alone"
    );
}

// ---------------------------------------------------------------------------
// V4 — the cap is only as good as the price behind it
// ---------------------------------------------------------------------------

#[test]
fn v4_a_stale_feed_cannot_authorise_a_withdrawal() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    // Push the clock past MAX_STALENESS_SECS without republishing. A frozen
    // price is the dangerous case: in a falling market it would value the
    // withdrawal far above what the cap intended.
    let mut clock = h
        .svm
        .get_sysvar::<anchor_lang::solana_program::clock::Clock>();
    clock.unix_timestamp = FEED_PUBLISH_TS + 181;
    h.svm.set_sysvar(&clock);
    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                h.feed,
                LAMPORTS_PER_SOL,
            )],
        ),
        "StalePrice",
    );
}

#[test]
fn v4_a_feed_that_was_never_updated_cannot_authorise_a_withdrawal() {
    let mut h = setup_with(FirstPrice::Never);
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);

    // The staleness guard has two clauses and only the age one had a test. The
    // age clause does not fire here: `publish_ts` is 0 and the clock is near the
    // epoch, so `now - 0` is well inside MAX_STALENESS_SECS. Asserting that
    // first, because otherwise a pass would prove nothing about the clause this
    // test exists for -- `publish_ts > 0` is the only thing refusing a
    // withdrawal priced against a feed that never carried a price.
    let clock = h
        .svm
        .get_sysvar::<anchor_lang::solana_program::clock::Clock>();
    assert!(
        clock.unix_timestamp <= 180,
        "clock is {}, so the age clause would refuse this on its own and the \
         test would not exercise `publish_ts > 0`",
        clock.unix_timestamp
    );

    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                h.feed,
                LAMPORTS_PER_SOL,
            )],
        ),
        "StalePrice",
    );
}

#[test]
fn v4_a_different_feed_account_is_refused() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);

    // A second, attacker-controlled feed reporting an absurd price. It is a
    // genuine `Feed` owned by this program, so only the address check stops it.
    let publisher_id = [77u8; 32];
    let feed_id = [99u8; 32];
    let key0 = feed_key_at(100).verifying_key().to_bytes();
    let rogue = Pubkey::find_program_address(
        &[
            b"feed",
            &permafrost::pq_core::feed_seed_hash(&publisher_id, &feed_id, &key0),
        ],
        &h.program_id,
    )
    .0;
    send(
        &mut h.svm,
        &h.payer,
        &[Instruction::new_with_bytes(
            h.program_id,
            &permafrost::instruction::InitFeed {
                publisher_id,
                feed_id,
                key0,
            }
            .data(),
            permafrost::accounts::InitFeed {
                payer: h.payer.pubkey(),
                feed: rogue,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        )],
    )
    .expect("rogue feed created");

    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                rogue,
                LAMPORTS_PER_SOL,
            )],
        ),
        "WrongFeed",
    );
}

// ---------------------------------------------------------------------------
// V5 — only the owner may use the hot path
// ---------------------------------------------------------------------------

#[test]
fn v5_a_non_owner_signer_is_refused() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let stranger = Keypair::new();
    h.svm.airdrop(&stranger.pubkey(), LAMPORTS_PER_SOL).unwrap();

    let ix = Instruction::new_with_bytes(
        h.program_id,
        &permafrost::instruction::WithdrawEd25519 {
            amount: LAMPORTS_PER_SOL,
        }
        .data(),
        permafrost::accounts::WithdrawEd25519 {
            owner: stranger.pubkey(),
            vault: h.vault,
            feed: h.feed,
            destination: stranger.pubkey(),
        }
        .to_account_metas(None),
    );
    assert_failed_with(
        send_signed(&mut h.svm, &h.payer, &stranger, &[ix]),
        "NotOwner",
    );
}

// ---------------------------------------------------------------------------
// V6 — lockdown closes the hot path and leaves the PQ path working
// ---------------------------------------------------------------------------

#[test]
fn v6_lockdown_disables_ed25519_but_not_the_pq_path() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);

    let ix = signed_lockdown(
        &h.program_id,
        &h.vault,
        0,
        &vault_key_at(0),
        vault_key_bytes_at(1),
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("lockdown");

    let v = read_vault(&h.svm, &h.vault);
    assert_eq!(v.mode, permafrost::state::VaultMode::PqOnly);
    assert_eq!(
        v.seq, 1,
        "lockdown spends a key position like any other action"
    );
    assert_eq!(v.current_key, vault_key_bytes_at(1));

    // The hot key is now dead, permanently — there is no instruction back.
    h.svm.expire_blockhash();
    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                h.feed,
                LAMPORTS_PER_SOL,
            )],
        ),
        "VaultLocked",
    );

    // The quantum-safe path still works, from the rotated key at position 1.
    h.svm.expire_blockhash();
    let destination = Pubkey::new_unique();
    let amount = LAMPORTS_PER_SOL;
    let withdraw = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        1,
        amount,
        &destination,
        &vault_key_at(1),
        vault_key_bytes_at(2),
        amount,
        &destination,
    );
    send(&mut h.svm, &h.payer, &[withdraw]).expect("withdraw_pq after lockdown");
    assert_eq!(h.svm.get_account(&destination).unwrap().lamports, amount);
}

#[test]
fn v6_a_withdrawal_signature_cannot_be_replayed_as_a_lockdown() {
    // The action discriminant is inside the signed bytes, so the two messages
    // are not interchangeable even at the same position.
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    let next_key = vault_key_bytes_at(1);

    // A valid withdrawal signature, submitted through `lockdown`.
    let digest = VaultAction {
        program_id: &h.program_id.to_bytes(),
        vault: &h.vault.to_bytes(),
        seq: 0,
        action: VaultActionKind::WithdrawSol,
        amount: LAMPORTS_PER_SOL,
        destination: &destination.to_bytes(),
        next_key: &next_key,
    }
    .digest();
    let mut rng = SplitMix64(SALT_SEED);
    let signature: [u8; WOTS_SIG_LEN] = vault_key_at(0)
        .sign_at(0, &digest, |b| rng.fill(b))
        .expect("sign")
        .to_bytes();
    let ix = Instruction::new_with_bytes(
        h.program_id,
        &permafrost::instruction::Lockdown {
            seq: 0,
            next_key,
            signature,
        }
        .data(),
        permafrost::accounts::Lockdown { vault: h.vault }.to_account_metas(None),
    );
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "InvalidSignature");
    assert_eq!(
        read_vault(&h.svm, &h.vault).mode,
        permafrost::state::VaultMode::Hybrid,
        "the vault must not have locked down"
    );
}

// ---------------------------------------------------------------------------
// V7 — the vault must stay rent-exempt
// ---------------------------------------------------------------------------

#[test]
fn v7_a_withdrawal_below_the_rent_floor_is_refused() {
    let mut h = setup();
    // Straight after open_vault the balance *is* the rent-exempt minimum --
    // that is what the payer funded it with. Reading it beats computing it:
    // an earlier guess of 0.001 SOL was under the real ~0.0039 and made this
    // test fail for the wrong reason, looking like a broken floor check.
    let rent_minimum = h.svm.get_account(&h.vault).unwrap().lamports;

    deposit(&mut h, LAMPORTS_PER_SOL);
    let balance = h.svm.get_account(&h.vault).unwrap().lamports;
    assert!(balance > rent_minimum);
    let destination = Pubkey::new_unique();

    // Taking everything would drop the account below rent-exemption and the
    // runtime would delete it -- taking the key chain with it, so any funds
    // still inside would be unreachable by any signature.
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        balance,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        balance,
        &destination,
    );
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "RentFloor");
    assert_eq!(
        read_vault(&h.svm, &h.vault).seq,
        0,
        "the position must not be spent"
    );

    // Draining down to exactly the minimum is allowed.
    h.svm.expire_blockhash();
    let safe = balance - rent_minimum;
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        safe,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        safe,
        &destination,
    );
    send(&mut h.svm, &h.payer, &[ix]).expect("a withdrawal down to the floor is allowed");
    assert_eq!(
        h.svm.get_account(&h.vault).unwrap().lamports,
        rent_minimum,
        "the vault must be left exactly rent-exempt"
    );
}

#[test]
fn v7_zero_amounts_are_refused_on_both_paths() {
    let mut h = setup();
    deposit(&mut h, LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    let ix = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        0,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        0,
        &destination,
    );
    assert_failed_with(send(&mut h.svm, &h.payer, &[ix]), "ZeroAmount");
    h.svm.expire_blockhash();
    assert_failed_with(
        send_signed(
            &mut h.svm,
            &h.payer,
            &h.owner,
            &[withdraw_ed25519_ix(
                h.program_id,
                h.owner.pubkey(),
                h.vault,
                h.feed,
                0,
            )],
        ),
        "ZeroAmount",
    );
}

// ---------------------------------------------------------------------------
// V8 — rounding is conservative on-chain, not just in the unit tests
// ---------------------------------------------------------------------------

#[test]
fn v8_one_lamport_still_costs_the_allowance_something() {
    // The dust attack: if a sub-cent withdrawal rounded to zero USD, a loop of
    // them would drain the vault without ever touching the cap. Proven on-chain
    // here, not only in pq-core's unit tests.
    let mut h = setup();
    deposit(&mut h, LAMPORTS_PER_SOL);
    send_signed(
        &mut h.svm,
        &h.payer,
        &h.owner,
        &[withdraw_ed25519_ix(
            h.program_id,
            h.owner.pubkey(),
            h.vault,
            h.feed,
            1,
        )],
    )
    .expect("one lamport withdrawal");
    assert_eq!(
        read_vault(&h.svm, &h.vault).spent_usd_e6,
        1,
        "one lamport must cost at least one unit of the allowance"
    );
}

// ---------------------------------------------------------------------------
// V9 — policy is in the PDA, so it cannot be front-run
// ---------------------------------------------------------------------------

#[test]
fn v9_a_different_policy_gives_a_different_address() {
    let h = setup();
    let key0 = vault_key_bytes_at(0);
    let owner = h.owner.pubkey().to_bytes();
    let feed = h.feed.to_bytes();

    let mine = vault_seed_hash(&key0, &owner, &feed, DAILY_LIMIT);
    // An attacker front-running with a bigger allowance...
    assert_ne!(mine, vault_seed_hash(&key0, &owner, &feed, u64::MAX));
    // ...or a feed they control...
    assert_ne!(
        mine,
        vault_seed_hash(&key0, &owner, &[1u8; 32], DAILY_LIMIT)
    );
    // ...or themselves as owner...
    assert_ne!(mine, vault_seed_hash(&key0, &[2u8; 32], &feed, DAILY_LIMIT));
    // ...or their own first key, only ever creates a *different* vault.
    assert_ne!(
        mine,
        vault_seed_hash(&vault_key_bytes_at(9), &owner, &feed, DAILY_LIMIT)
    );
}

// ---------------------------------------------------------------------------
// V10 — the measurement that constrains the design
// ---------------------------------------------------------------------------

#[test]
fn v10_measure_compute_units_and_transaction_sizes() {
    let mut h = setup();
    deposit(&mut h, 10 * LAMPORTS_PER_SOL);
    let destination = Pubkey::new_unique();
    let amount = LAMPORTS_PER_SOL;

    let withdraw = signed_withdraw_pq(
        &h.program_id,
        &h.vault,
        0,
        amount,
        &destination,
        &vault_key_at(0),
        vault_key_bytes_at(1),
        amount,
        &destination,
    );
    let withdraw_data = withdraw.data.len();
    let blockhash = h.svm.latest_blockhash();
    let msg = Message::new_with_blockhash(
        std::slice::from_ref(&withdraw),
        Some(&h.payer.pubkey()),
        &blockhash,
    );
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[&h.payer]).unwrap();
    let withdraw_tx_bytes = bincode::serialize(&tx).unwrap().len();
    let withdraw_meta = h.svm.send_transaction(tx).expect("withdraw_pq");

    h.svm.expire_blockhash();
    let lockdown = signed_lockdown(
        &h.program_id,
        &h.vault,
        1,
        &vault_key_at(1),
        vault_key_bytes_at(2),
    );
    let lockdown_data = lockdown.data.len();
    let blockhash = h.svm.latest_blockhash();
    let msg = Message::new_with_blockhash(
        std::slice::from_ref(&lockdown),
        Some(&h.payer.pubkey()),
        &blockhash,
    );
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[&h.payer]).unwrap();
    let lockdown_tx_bytes = bincode::serialize(&tx).unwrap().len();
    let lockdown_meta = h.svm.send_transaction(tx).expect("lockdown");

    println!("\n--- vault measurements (V10) ---");
    println!("withdraw_pq  instruction data : {withdraw_data} bytes");
    println!("withdraw_pq  transaction      : {withdraw_tx_bytes} / {TX_PACKET_LIMIT} bytes");
    println!(
        "withdraw_pq  compute units    : {}",
        withdraw_meta.compute_units_consumed
    );
    println!("lockdown     instruction data : {lockdown_data} bytes");
    println!("lockdown     transaction      : {lockdown_tx_bytes} / {TX_PACKET_LIMIT} bytes");
    println!(
        "lockdown     compute units    : {}",
        lockdown_meta.compute_units_consumed
    );
    println!(
        "slack: withdraw_pq {} bytes, lockdown {} bytes (one account key costs 33)",
        TX_PACKET_LIMIT - withdraw_tx_bytes,
        TX_PACKET_LIMIT - lockdown_tx_bytes
    );

    // The constraint, asserted rather than printed: this is the tightest
    // transaction in the program, and exceeding the packet limit would mean a
    // buffer-PDA redesign.
    assert!(
        withdraw_tx_bytes <= TX_PACKET_LIMIT,
        "withdraw_pq is {withdraw_tx_bytes} bytes, over the {TX_PACKET_LIMIT}-byte limit"
    );
    assert!(lockdown_tx_bytes <= TX_PACKET_LIMIT);
    // A real submission adds a ComputeBudget instruction, so keep headroom for
    // it rather than discovering the overflow in production.
    assert!(
        TX_PACKET_LIMIT - withdraw_tx_bytes >= 8,
        "no room for the ComputeBudget instruction"
    );
}
