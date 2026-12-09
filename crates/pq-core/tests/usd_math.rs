//! The USD cap arithmetic from `plan.md` §6.2.
//!
//! This decides how much the Ed25519 hot key may move, so a rounding or
//! overflow mistake here is the difference between a capped key and an
//! uncapped one. It is the one piece of vault logic that can be tested
//! exhaustively without a validator.

use pq_core::{usd_e6_for_lamports as usd, UsdMathError, EXPO_MAX, EXPO_MIN};

const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

#[test]
fn m1_a_round_price_gives_the_obvious_answer() {
    // 1 SOL at $187.23 -> $187.23
    assert_eq!(usd(LAMPORTS_PER_SOL, 18723, -2).unwrap(), 187_230_000);
    // 10 SOL at $60.00
    assert_eq!(usd(10 * LAMPORTS_PER_SOL, 6000, -2).unwrap(), 600_000_000);
    // 0.5 SOL at $100
    assert_eq!(usd(LAMPORTS_PER_SOL / 2, 100, 0).unwrap(), 50_000_000);
}

#[test]
fn m2_a_real_feed_price_converts() {
    // The SOL/USD mantissa actually published to devnet: 6222e-2 = $62.22.
    assert_eq!(usd(LAMPORTS_PER_SOL, 6222, -2).unwrap(), 62_220_000);
    assert_eq!(usd(3 * LAMPORTS_PER_SOL, 6222, -2).unwrap(), 186_660_000);
}

#[test]
fn m3_rounding_is_always_up_so_dust_cannot_be_free() {
    // The attack this defends against: if a sub-cent withdrawal rounded to
    // zero, a loop of them would drain the vault without touching the cap.
    // One lamport at $62.22 is 6.222e-8 USD, which is 0 at 1e6 precision --
    // it must still cost 1.
    assert_eq!(usd(1, 6222, -2).unwrap(), 1);
    assert_eq!(
        usd(1, 1, -18).unwrap(),
        1,
        "the smallest possible value still costs 1"
    );
    // Exact values are not inflated by the rounding.
    assert_eq!(usd(LAMPORTS_PER_SOL, 1, 0).unwrap(), 1_000_000);
    // Just over an exact value rounds up by exactly one unit.
    assert_eq!(usd(LAMPORTS_PER_SOL + 1, 1, 0).unwrap(), 1_000_001);
}

#[test]
fn m4_the_exponent_range_is_handled_at_both_ends() {
    // expo = EXPO_MAX = 0: price is whole dollars.
    assert_eq!(usd(LAMPORTS_PER_SOL, 250, EXPO_MAX).unwrap(), 250_000_000);
    // expo = EXPO_MIN = -18: the shift lands on the denominator.
    assert_eq!(usd(LAMPORTS_PER_SOL, 999_999_999, EXPO_MIN).unwrap(), 1);
    // expo = -6 is the boundary where the shift is exactly zero.
    assert_eq!(usd(LAMPORTS_PER_SOL, 62_220_000, -6).unwrap(), 62_220_000);
    // Out of range is refused, not clamped.
    assert_eq!(usd(1, 100, EXPO_MIN - 1), Err(UsdMathError::InvalidPrice));
    assert_eq!(usd(1, 100, EXPO_MAX + 1), Err(UsdMathError::InvalidPrice));
}

#[test]
fn m5_a_non_positive_price_cannot_make_a_withdrawal_free() {
    // A zero or negative price would otherwise value any amount at 0 USD and
    // bypass the cap entirely. The program checks price > 0 on publish too,
    // so this is defence in depth.
    assert_eq!(
        usd(LAMPORTS_PER_SOL, 0, -2),
        Err(UsdMathError::InvalidPrice)
    );
    assert_eq!(
        usd(LAMPORTS_PER_SOL, -18723, -2),
        Err(UsdMathError::InvalidPrice)
    );
}

#[test]
fn m6_extreme_but_representable_inputs_do_not_overflow() {
    // Whole supply-scale amount at the largest 9-digit mantissa and expo 0.
    // ~6e17 lamports x ~1e9 x 1e6 is about 6e32: inside u128, outside u64, so
    // the result must be reported as an overflow rather than wrapping.
    let supply_ish = 600_000_000 * LAMPORTS_PER_SOL;
    assert_eq!(usd(supply_ish, 999_999_999, 0), Err(UsdMathError::Overflow));
    // u64::MAX lamports at a tiny price stays representable.
    assert!(usd(u64::MAX, 1, -18).is_ok());
    // A realistic large withdrawal is fine.
    assert_eq!(
        usd(1_000_000 * LAMPORTS_PER_SOL, 6222, -2).unwrap(),
        62_220_000_000_000
    );
}

#[test]
fn m7_zero_lamports_costs_nothing() {
    // deposit/withdraw both reject amount == 0 separately; this just confirms
    // the maths does not round 0 up to 1.
    assert_eq!(usd(0, 6222, -2).unwrap(), 0);
}

#[test]
fn m8_the_value_is_monotonic_in_the_amount() {
    // A larger withdrawal must never cost less against the cap.
    let mut previous = 0;
    for lamports in [1u64, 2, 999, 1_000_000, 1_000_000_001, 5_000_000_000] {
        let value = usd(lamports, 6222, -2).unwrap();
        assert!(
            value >= previous,
            "{lamports} lamports valued below a smaller amount"
        );
        previous = value;
    }
}
