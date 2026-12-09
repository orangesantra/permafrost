//! The checks from `plan.md` §7.2 step 3, as pure functions.
//!
//! This is the publisher's only defence against signing a bad price. A
//! Winternitz key is one-time, so a price that should not have been published
//! cannot be retracted and re-signed at the same position — the feed carries it
//! until the next update. That makes these checks worth more than their size
//! suggests, and worth testing without a network.
//!
//! All comparisons are exact integer arithmetic on `(mantissa, expo)`. Nothing
//! here may touch `f64` (CLAUDE.md rule 3).

use pq_core::{EXPO_MAX, EXPO_MIN, MAX_FUTURE_SKEW_SECS, MAX_STALENESS_SECS};

/// How old CoinGecko's `last_updated_at` may be.
///
/// `plan.md` §7.2 says 5 minutes. We use [`MAX_STALENESS_SECS`] (180 s)
/// instead, because the program does **not** bound `source_ts` — it only checks
/// `source_ts <= publish_ts` and that `publish_ts` is not in the future. So
/// publishing a 5-minute-old price with a fresh `publish_ts` would present
/// stale data as current to any consumer that looks at `publish_ts`. Keeping
/// the publisher's bound equal to the protocol's own staleness limit closes
/// that gap at the only place that can.
pub const MAX_SOURCE_AGE_SECS: i64 = MAX_STALENESS_SECS;

/// A price read from CoinGecko, already parsed away from any float.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub mantissa: i64,
    pub expo: i32,
    /// CoinGecko's `last_updated_at`.
    pub source_ts: i64,
    /// Pool liquidity in whole USD, where the endpoint reports it.
    pub liquidity_usd: Option<u64>,
}

/// What the publisher knows about the feed before this read.
#[derive(Debug, Clone, Copy, Default)]
pub struct LastPublished {
    /// `None` for a feed that has never been updated.
    pub price: Option<(i64, i32)>,
    pub source_ts: i64,
}

/// A large move seen once and held back, waiting for the next read to agree.
#[derive(Debug, Clone, Copy, Default)]
pub struct PendingMove {
    pub price: Option<(i64, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Publish,
    Skip(SkipReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SkipReason {
    #[error("source timestamp is {age_secs}s old, limit is {limit}s")]
    Stale { age_secs: i64, limit: i64 },
    #[error("source timestamp is {skew}s in the future, limit is {limit}s")]
    FutureSource { skew: i64, limit: i64 },
    #[error("source timestamp {got} is not newer than the published {have}")]
    NotNewer { got: i64, have: i64 },
    #[error("liquidity ${got} is below the ${floor} floor")]
    ThinLiquidity { got: u64, floor: u64 },
    #[error("endpoint reported no liquidity, but this feed requires a floor")]
    LiquidityUnknown,
    #[error("price moved {pct}%, limit is {limit}%; holding for confirmation")]
    UnconfirmedMove { pct: u64, limit: u32 },
    #[error("exponent {expo} is outside {EXPO_MIN}..={EXPO_MAX}")]
    ExpoOutOfRange { expo: i32 },
    #[error("price must be positive, got {mantissa}")]
    NonPositivePrice { mantissa: i64 },
}

/// Exact value of `(mantissa, expo)` scaled to `target_expo`, as `i128`.
///
/// With 9 significant digits and `expo >= -18`, the widest result is about
/// `1e27`, well inside `i128`.
fn scaled(mantissa: i64, expo: i32, target_expo: i32) -> Option<i128> {
    let shift = u32::try_from(expo - target_expo).ok()?;
    let factor = 10i128.checked_pow(shift)?;
    i128::from(mantissa).checked_mul(factor)
}

/// `|a - b| / b` as whole percent, rounded down. `None` if `b` is not positive
/// or the comparison would overflow.
pub fn deviation_pct(a: (i64, i32), b: (i64, i32)) -> Option<u64> {
    let target = a.1.min(b.1);
    let av = scaled(a.0, a.1, target)?;
    let bv = scaled(b.0, b.1, target)?;
    if bv <= 0 {
        return None;
    }
    let delta = (av - bv).unsigned_abs();
    let pct = delta.checked_mul(100)? / bv.unsigned_abs();
    u64::try_from(pct).ok()
}

/// Decide whether `obs` may be signed.
///
/// `now` is the publisher's clock. `pending` carries a move that was held back
/// on the previous read; when the new read agrees with it, the move is released
/// — that is the "same move shows up on 2 consecutive reads" rule from §7.2.
/// The caller must store the returned [`PendingMove`].
pub fn check(
    obs: &Observation,
    last: &LastPublished,
    pending: &PendingMove,
    min_liquidity_usd: Option<u64>,
    max_deviation_pct: u32,
    now: i64,
) -> (Verdict, PendingMove) {
    let hold = PendingMove {
        price: Some((obs.mantissa, obs.expo)),
    };
    let clear = PendingMove { price: None };

    // The price itself must be representable before anything else is worth
    // checking: these are the same bounds the program enforces, so failing
    // here means the transaction would have been rejected on-chain.
    if obs.mantissa <= 0 {
        return (
            Verdict::Skip(SkipReason::NonPositivePrice {
                mantissa: obs.mantissa,
            }),
            clear,
        );
    }
    if !(EXPO_MIN..=EXPO_MAX).contains(&obs.expo) {
        return (
            Verdict::Skip(SkipReason::ExpoOutOfRange { expo: obs.expo }),
            clear,
        );
    }

    // Freshness. A source clock ahead of ours is a config or upstream problem,
    // not a fresh price, so it is rejected rather than clamped.
    let age = now - obs.source_ts;
    if age > MAX_SOURCE_AGE_SECS {
        return (
            Verdict::Skip(SkipReason::Stale {
                age_secs: age,
                limit: MAX_SOURCE_AGE_SECS,
            }),
            clear,
        );
    }
    if age < -MAX_FUTURE_SKEW_SECS {
        return (
            Verdict::Skip(SkipReason::FutureSource {
                skew: -age,
                limit: MAX_FUTURE_SKEW_SECS,
            }),
            clear,
        );
    }
    // The program requires publish_ts to strictly increase, and re-signing the
    // same observation would spend a key position for no new information.
    if last.price.is_some() && obs.source_ts <= last.source_ts {
        return (
            Verdict::Skip(SkipReason::NotNewer {
                got: obs.source_ts,
                have: last.source_ts,
            }),
            clear,
        );
    }

    // Liquidity. A feed that asked for a floor must get a number to compare.
    if let Some(floor) = min_liquidity_usd {
        match obs.liquidity_usd {
            None => return (Verdict::Skip(SkipReason::LiquidityUnknown), clear),
            Some(got) if got < floor => {
                return (
                    Verdict::Skip(SkipReason::ThinLiquidity { got, floor }),
                    clear,
                )
            }
            Some(_) => {}
        }
    }

    // Deviation, against the last price actually published.
    let Some(previous) = last.price else {
        // First update for this feed: there is nothing to deviate from.
        return (Verdict::Publish, clear);
    };
    let Some(pct) = deviation_pct((obs.mantissa, obs.expo), previous) else {
        return (Verdict::Publish, clear);
    };
    if pct <= u64::from(max_deviation_pct) {
        return (Verdict::Publish, clear);
    }

    // A big move is allowed through only once a second read agrees with it,
    // which filters a single bad tick without censoring a real crash or rally.
    match pending.price {
        Some(held) if confirms(held, (obs.mantissa, obs.expo), max_deviation_pct) => {
            (Verdict::Publish, clear)
        }
        _ => (
            Verdict::Skip(SkipReason::UnconfirmedMove {
                pct,
                limit: max_deviation_pct,
            }),
            hold,
        ),
    }
}

/// Whether a second read agrees with the move held from the first.
///
/// "The same move" cannot mean an identical price — the next tick will differ
/// slightly. It means the new reading is near the held one, judged by the same
/// deviation budget.
fn confirms(held: (i64, i32), fresh: (i64, i32), max_deviation_pct: u32) -> bool {
    deviation_pct(fresh, held).is_some_and(|pct| pct <= u64::from(max_deviation_pct))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_765_238_400;

    fn obs(mantissa: i64, expo: i32) -> Observation {
        Observation {
            mantissa,
            expo,
            source_ts: NOW - 10,
            liquidity_usd: Some(1_000_000),
        }
    }

    fn published(mantissa: i64, expo: i32) -> LastPublished {
        LastPublished {
            price: Some((mantissa, expo)),
            source_ts: NOW - 60,
        }
    }

    fn run(o: &Observation, last: &LastPublished, pending: &PendingMove) -> (Verdict, PendingMove) {
        check(o, last, pending, Some(250_000), 25, NOW)
    }

    #[test]
    fn c1_deviation_is_exact_across_exponents() {
        // 1.00 vs 1.25 expressed with different exponents must still read 25%.
        assert_eq!(deviation_pct((125, -2), (100, -2)), Some(25));
        assert_eq!(deviation_pct((1_250_000, -6), (1, 0)), Some(25));
        assert_eq!(deviation_pct((75, -2), (100, -2)), Some(25));
        // No change.
        assert_eq!(deviation_pct((100, -2), (1, 0)), Some(0));
        // A real long-tail price, down 50%.
        assert_eq!(
            deviation_pct((287_297_148, -10), (574_594_297, -10)),
            Some(50)
        );
    }

    #[test]
    fn c2_deviation_never_divides_by_a_non_positive_price() {
        assert_eq!(deviation_pct((100, -2), (0, 0)), None);
        assert_eq!(deviation_pct((100, -2), (-5, 0)), None);
    }

    #[test]
    fn c3_a_first_update_has_nothing_to_deviate_from() {
        let (v, p) = run(
            &obs(18723, -2),
            &LastPublished::default(),
            &PendingMove::default(),
        );
        assert_eq!(v, Verdict::Publish);
        assert!(p.price.is_none());
    }

    #[test]
    fn c4_a_small_move_publishes() {
        let (v, _) = run(
            &obs(19000, -2),
            &published(18723, -2),
            &PendingMove::default(),
        );
        assert_eq!(v, Verdict::Publish);
    }

    #[test]
    fn c5_a_large_move_is_held_then_released_on_confirmation() {
        let spike = obs(30000, -2); // +60% on 187.23
        let last = published(18723, -2);

        // First read: held back, and returned for the caller to remember.
        let (v, pending) = run(&spike, &last, &PendingMove::default());
        assert!(matches!(
            v,
            Verdict::Skip(SkipReason::UnconfirmedMove { .. })
        ));
        assert_eq!(pending.price, Some((30000, -2)));

        // Second read agreeing with it: released.
        let again = Observation {
            source_ts: NOW - 5,
            ..obs(30100, -2)
        };
        let (v, cleared) = run(&again, &last, &pending);
        assert_eq!(v, Verdict::Publish);
        assert!(
            cleared.price.is_none(),
            "a released move must not stay pending, or the next spike publishes unchecked"
        );
    }

    #[test]
    fn c6_a_second_unrelated_spike_does_not_confirm_the_first() {
        // The rule is "the same move twice", not "any two large moves".
        let last = published(18723, -2);
        let (_, pending) = run(&obs(30000, -2), &last, &PendingMove::default());
        let elsewhere = Observation {
            source_ts: NOW - 5,
            ..obs(5000, -2)
        };
        let (v, still) = run(&elsewhere, &last, &pending);
        assert!(matches!(
            v,
            Verdict::Skip(SkipReason::UnconfirmedMove { .. })
        ));
        assert_eq!(still.price, Some((5000, -2)));
    }

    #[test]
    fn c7_stale_and_future_sources_are_rejected() {
        let stale = Observation {
            source_ts: NOW - MAX_SOURCE_AGE_SECS - 1,
            ..obs(18723, -2)
        };
        assert!(matches!(
            run(&stale, &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::Stale { .. })
        ));

        let ahead = Observation {
            source_ts: NOW + MAX_FUTURE_SKEW_SECS + 1,
            ..obs(18723, -2)
        };
        assert!(matches!(
            run(&ahead, &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::FutureSource { .. })
        ));

        // Just inside both bounds.
        let edge = Observation {
            source_ts: NOW - MAX_SOURCE_AGE_SECS,
            ..obs(18723, -2)
        };
        assert_eq!(
            run(&edge, &LastPublished::default(), &PendingMove::default()).0,
            Verdict::Publish
        );
    }

    #[test]
    fn c8_a_repeated_observation_is_not_republished() {
        // Re-signing the same reading would spend a one-time key position for
        // no new information, and the program requires publish_ts to increase.
        let last = LastPublished {
            price: Some((18723, -2)),
            source_ts: NOW - 10,
        };
        let (v, _) = run(&obs(18723, -2), &last, &PendingMove::default());
        assert!(matches!(v, Verdict::Skip(SkipReason::NotNewer { .. })));
    }

    #[test]
    fn c9_liquidity_floor_is_enforced_and_requires_a_number() {
        let thin = Observation {
            liquidity_usd: Some(1_000),
            ..obs(18723, -2)
        };
        assert!(matches!(
            run(&thin, &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::ThinLiquidity {
                got: 1_000,
                floor: 250_000
            })
        ));

        let unknown = Observation {
            liquidity_usd: None,
            ..obs(18723, -2)
        };
        assert!(matches!(
            run(&unknown, &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::LiquidityUnknown)
        ));

        // A feed with no floor configured tolerates a missing number.
        let (v, _) = check(
            &unknown,
            &published(18723, -2),
            &PendingMove::default(),
            None,
            25,
            NOW,
        );
        assert_eq!(v, Verdict::Publish);
    }

    #[test]
    fn c10_unrepresentable_prices_are_rejected_before_anything_else() {
        // These would fail on-chain, so catching them here saves a key position.
        for bad in [obs(0, -2), obs(-1, -2)] {
            assert!(matches!(
                run(&bad, &published(18723, -2), &PendingMove::default()).0,
                Verdict::Skip(SkipReason::NonPositivePrice { .. })
            ));
        }
        assert!(matches!(
            run(&obs(1, -19), &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::ExpoOutOfRange { expo: -19 })
        ));
        assert!(matches!(
            run(&obs(1, 1), &published(18723, -2), &PendingMove::default()).0,
            Verdict::Skip(SkipReason::ExpoOutOfRange { expo: 1 })
        ));
    }

    #[test]
    fn c11_a_held_move_does_not_bypass_the_other_checks() {
        // Confirmation releases the deviation check only. A confirmed move that
        // is also stale must still be refused.
        let last = published(18723, -2);
        let (_, pending) = run(&obs(30000, -2), &last, &PendingMove::default());
        let confirmed_but_stale = Observation {
            source_ts: NOW - MAX_SOURCE_AGE_SECS - 1,
            ..obs(30100, -2)
        };
        assert!(matches!(
            run(&confirmed_but_stale, &last, &pending).0,
            Verdict::Skip(SkipReason::Stale { .. })
        ));
    }
}
