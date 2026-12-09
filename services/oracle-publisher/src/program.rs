//! Wire encoding for the Permafrost program: `update_price` instruction data
//! and the `Feed` account layout.
//!
//! Hand-encoded rather than borrowed from the `permafrost` crate. Depending on
//! the program crate would pull `anchor-lang` into this binary, and
//! `anchor-lang` is the half of the dependency graph that is sensitive to the
//! wincode pins (`docs/decisions.md` D10) — a 28-error IDL failure that takes
//! 20 minutes to surface. Borsh for these types is just little-endian fields
//! and raw arrays, so the encoding is a few lines.
//!
//! The discriminators are copied from `target/idl/permafrost.json`, and a test
//! re-derives them from Anchor's own rule so a drift cannot pass silently.

use pq_core::{WOTS_KEY_LEN, WOTS_SIG_LEN};

/// Anchor's `update_price` discriminator: `sha256("global:update_price")[..8]`.
pub const UPDATE_PRICE_DISCRIMINATOR: [u8; 8] = [0x3d, 0x22, 0x75, 0x9b, 0x4b, 0x22, 0x7b, 0xd0];
/// Anchor's `init_feed` discriminator.
pub const INIT_FEED_DISCRIMINATOR: [u8; 8] = [0xcb, 0x32, 0x8f, 0x92, 0xaa, 0x22, 0x2e, 0x5d];
/// Anchor's `Feed` account discriminator: `sha256("account:Feed")[..8]`.
pub const FEED_DISCRIMINATOR: [u8; 8] = [0x45, 0xbf, 0x10, 0xe3, 0x84, 0xbb, 0x54, 0xe3];

/// Serialised size of `update_price` instruction data.
pub const UPDATE_PRICE_DATA_LEN: usize = 8 + 8 + 8 + 4 + 8 + 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN;
/// Serialised size of the `Feed` account, including its discriminator.
pub const FEED_ACCOUNT_LEN: usize = 8 + 32 + 32 + WOTS_KEY_LEN + 8 + 8 + 4 + 8 + 8 + 8 + 8 + 1;

/// The `Feed` account as stored on-chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    pub publisher_id: [u8; 32],
    pub feed_id: [u8; 32],
    /// Verifying key for position [`Feed::seq`] — the next signature must come
    /// from this key and no other.
    pub current_key: [u8; WOTS_KEY_LEN],
    /// The key position to sign at. There is no local counter; this is it.
    pub seq: u64,
    pub price: i64,
    pub expo: i32,
    pub liquidity_usd: u64,
    pub source_ts: i64,
    pub publish_ts: i64,
    pub last_update_slot: u64,
    pub bump: u8,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("feed account is {got} bytes, expected {FEED_ACCOUNT_LEN}")]
    Length { got: usize },
    #[error("account discriminator {got:02x?} does not match the expected type; wrong address or wrong program")]
    Discriminator { got: [u8; 8] },
    #[error("vault mode {got} is unknown; this client is older than the program")]
    UnknownMode { got: u8 },
}

/// A little-endian reader that cannot read past its slice.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        out.copy_from_slice(&self.bytes[self.at..self.at + N]);
        self.at += N;
        out
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take::<8>())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take::<8>())
    }
    fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.take::<4>())
    }
    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }
}

impl Feed {
    /// Decode raw account data.
    ///
    /// The length is checked first so the reader can index without bounds
    /// checks, and the discriminator is checked before any field is trusted —
    /// reading a non-Feed account as a Feed would produce a plausible-looking
    /// `seq` and sign at the wrong key position.
    pub fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() != FEED_ACCOUNT_LEN {
            return Err(DecodeError::Length { got: data.len() });
        }
        let mut r = Reader::new(data);
        let discriminator = r.take::<8>();
        if discriminator != FEED_DISCRIMINATOR {
            return Err(DecodeError::Discriminator { got: discriminator });
        }
        Ok(Self {
            publisher_id: r.take::<32>(),
            feed_id: r.take::<32>(),
            current_key: r.take::<WOTS_KEY_LEN>(),
            seq: r.u64(),
            price: r.i64(),
            expo: r.i32(),
            liquidity_usd: r.u64(),
            source_ts: r.i64(),
            publish_ts: r.i64(),
            last_update_slot: r.u64(),
            bump: r.u8(),
        })
    }
}

/// Arguments to `update_price`, in declaration order.
pub struct UpdatePriceArgs<'a> {
    pub seq: u64,
    pub price: i64,
    pub expo: i32,
    pub liquidity_usd: u64,
    pub source_ts: i64,
    pub publish_ts: i64,
    pub next_key: &'a [u8; WOTS_KEY_LEN],
    pub signature: &'a [u8; WOTS_SIG_LEN],
}

impl UpdatePriceArgs<'_> {
    /// Instruction data: discriminator followed by borsh-encoded arguments.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(UPDATE_PRICE_DATA_LEN);
        out.extend_from_slice(&UPDATE_PRICE_DISCRIMINATOR);
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.price.to_le_bytes());
        out.extend_from_slice(&self.expo.to_le_bytes());
        out.extend_from_slice(&self.liquidity_usd.to_le_bytes());
        out.extend_from_slice(&self.source_ts.to_le_bytes());
        out.extend_from_slice(&self.publish_ts.to_le_bytes());
        out.extend_from_slice(self.next_key);
        out.extend_from_slice(self.signature);
        debug_assert_eq!(out.len(), UPDATE_PRICE_DATA_LEN);
        out
    }
}

/// Instruction data for `init_feed`.
pub fn encode_init_feed(
    publisher_id: &[u8; 32],
    feed_id: &[u8; 32],
    key0: &[u8; WOTS_KEY_LEN],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 32 + 32 + WOTS_KEY_LEN);
    out.extend_from_slice(&INIT_FEED_DISCRIMINATOR);
    out.extend_from_slice(publisher_id);
    out.extend_from_slice(feed_id);
    out.extend_from_slice(key0);
    out
}

// ---------------------------------------------------------------------------
// Vault
// ---------------------------------------------------------------------------

pub const OPEN_VAULT_DISCRIMINATOR: [u8; 8] = [0xb5, 0xf8, 0xe4, 0x43, 0x06, 0xaf, 0x25, 0xa7];
pub const DEPOSIT_DISCRIMINATOR: [u8; 8] = [0xf2, 0x23, 0xc6, 0x89, 0x52, 0xe1, 0xf2, 0xb6];
pub const WITHDRAW_PQ_DISCRIMINATOR: [u8; 8] = [0x2e, 0xab, 0xff, 0xc4, 0x6f, 0xe7, 0x83, 0x19];
pub const WITHDRAW_ED25519_DISCRIMINATOR: [u8; 8] =
    [0xf8, 0x91, 0x86, 0x5d, 0x68, 0x1c, 0x3e, 0x95];
pub const LOCKDOWN_DISCRIMINATOR: [u8; 8] = [0x15, 0x42, 0x66, 0x23, 0xe9, 0xbc, 0x8b, 0x09];
pub const VAULT_DISCRIMINATOR: [u8; 8] = [0xd3, 0x08, 0xe8, 0x2b, 0x02, 0x98, 0x75, 0x77];

/// `withdraw_pq` instruction data: discriminator + seq + amount + key + signature.
pub const WITHDRAW_PQ_DATA_LEN: usize = 8 + 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN;
/// `lockdown` carries no amount.
pub const LOCKDOWN_DATA_LEN: usize = 8 + 8 + WOTS_KEY_LEN + WOTS_SIG_LEN;
/// Serialised `Vault`, including its discriminator. `mode` is one byte.
pub const VAULT_ACCOUNT_LEN: usize = 8 + WOTS_KEY_LEN + 8 + 1 + 32 + 32 + 8 + 8 + 8 + 1;

/// How a vault may be spent. Encoded as the declaration index — see the
/// `v0_vault_mode_encoding_is_pinned` test in the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultMode {
    Hybrid,
    PqOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vault {
    pub current_key: [u8; WOTS_KEY_LEN],
    pub seq: u64,
    pub mode: VaultMode,
    pub owner_ed25519: [u8; 32],
    pub feed: [u8; 32],
    pub daily_limit_usd_e6: u64,
    pub window_day: i64,
    pub spent_usd_e6: u64,
    pub bump: u8,
}

impl Vault {
    pub fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() != VAULT_ACCOUNT_LEN {
            return Err(DecodeError::Length { got: data.len() });
        }
        let mut r = Reader::new(data);
        let discriminator = r.take::<8>();
        if discriminator != VAULT_DISCRIMINATOR {
            return Err(DecodeError::Discriminator { got: discriminator });
        }
        let current_key = r.take::<WOTS_KEY_LEN>();
        let seq = r.u64();
        let mode = match r.u8() {
            0 => VaultMode::Hybrid,
            1 => VaultMode::PqOnly,
            // An unknown mode means this client is older than the program.
            // Refusing beats guessing: treating it as Hybrid could present a
            // locked-down vault as having a live hot key.
            other => return Err(DecodeError::UnknownMode { got: other }),
        };
        Ok(Self {
            current_key,
            seq,
            mode,
            owner_ed25519: r.take::<32>(),
            feed: r.take::<32>(),
            daily_limit_usd_e6: r.u64(),
            window_day: r.i64(),
            spent_usd_e6: r.u64(),
            bump: r.u8(),
        })
    }

    /// Remaining allowance for `now`, mirroring `Vault::remaining_usd_e6`
    /// on-chain so the CLI and the program agree before a transaction is sent.
    pub fn remaining_usd_e6(&self, now: i64) -> u64 {
        if now.div_euclid(86_400) != self.window_day {
            self.daily_limit_usd_e6
        } else {
            self.daily_limit_usd_e6.saturating_sub(self.spent_usd_e6)
        }
    }
}

pub fn encode_open_vault(
    key0: &[u8; WOTS_KEY_LEN],
    owner_ed25519: &[u8; 32],
    daily_limit_usd_e6: u64,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + WOTS_KEY_LEN + 32 + 8);
    out.extend_from_slice(&OPEN_VAULT_DISCRIMINATOR);
    out.extend_from_slice(key0);
    out.extend_from_slice(owner_ed25519);
    out.extend_from_slice(&daily_limit_usd_e6.to_le_bytes());
    out
}

pub fn encode_deposit(amount: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&DEPOSIT_DISCRIMINATOR);
    out.extend_from_slice(&amount.to_le_bytes());
    out
}

pub fn encode_withdraw_pq(
    seq: u64,
    amount: u64,
    next_key: &[u8; WOTS_KEY_LEN],
    signature: &[u8; WOTS_SIG_LEN],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(WITHDRAW_PQ_DATA_LEN);
    out.extend_from_slice(&WITHDRAW_PQ_DISCRIMINATOR);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&amount.to_le_bytes());
    out.extend_from_slice(next_key);
    out.extend_from_slice(signature);
    debug_assert_eq!(out.len(), WITHDRAW_PQ_DATA_LEN);
    out
}

pub fn encode_withdraw_ed25519(amount: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&WITHDRAW_ED25519_DISCRIMINATOR);
    out.extend_from_slice(&amount.to_le_bytes());
    out
}

pub fn encode_lockdown(
    seq: u64,
    next_key: &[u8; WOTS_KEY_LEN],
    signature: &[u8; WOTS_SIG_LEN],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(LOCKDOWN_DATA_LEN);
    out.extend_from_slice(&LOCKDOWN_DISCRIMINATOR);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(next_key);
    out.extend_from_slice(signature);
    debug_assert_eq!(out.len(), LOCKDOWN_DATA_LEN);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// Anchor derives an instruction discriminator from `global:<snake_name>`
    /// and an account's from `account:<CamelName>`. Re-deriving them here means
    /// a rename in the program cannot silently produce a transaction the
    /// program rejects as an unknown instruction.
    fn anchor_discriminator(preimage: &str) -> [u8; 8] {
        let digest = Sha256::digest(preimage.as_bytes());
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    #[test]
    fn p1_discriminators_match_anchors_own_rule() {
        assert_eq!(
            anchor_discriminator("global:update_price"),
            UPDATE_PRICE_DISCRIMINATOR
        );
        assert_eq!(
            anchor_discriminator("global:init_feed"),
            INIT_FEED_DISCRIMINATOR
        );
        assert_eq!(anchor_discriminator("account:Feed"), FEED_DISCRIMINATOR);
    }

    #[test]
    fn p2_update_price_data_is_the_measured_size() {
        // 942 bytes. docs/measurements.md records the whole transaction at
        // 1,185 of the 1,232-byte limit, so this size is load-bearing: it is
        // most of the packet.
        assert_eq!(UPDATE_PRICE_DATA_LEN, 942);
        let args = UpdatePriceArgs {
            seq: 7,
            price: 132_218_473,
            expo: -6,
            liquidity_usd: 4_367_414,
            source_ts: 1_765_238_400,
            publish_ts: 1_765_238_430,
            next_key: &[0xAB; WOTS_KEY_LEN],
            signature: &[0xCD; WOTS_SIG_LEN],
        };
        let data = args.encode();
        assert_eq!(data.len(), 942);
        assert_eq!(&data[..8], &UPDATE_PRICE_DISCRIMINATOR);
        // seq is the first argument, little-endian, right after the discriminator.
        assert_eq!(&data[8..16], &7u64.to_le_bytes());
        // The signature is last and raw, not length-prefixed.
        assert_eq!(data[data.len() - 1], 0xCD);
    }

    fn sample_feed_bytes() -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&FEED_DISCRIMINATOR);
        v.extend_from_slice(&[0x11; 32]); // publisher_id
        v.extend_from_slice(&[0x22; 32]); // feed_id
        v.extend_from_slice(&[0x33; WOTS_KEY_LEN]); // current_key
        v.extend_from_slice(&9u64.to_le_bytes()); // seq
        v.extend_from_slice(&(-5i64).to_le_bytes()); // price (nonsense, but signed)
        v.extend_from_slice(&(-6i32).to_le_bytes()); // expo
        v.extend_from_slice(&1_234u64.to_le_bytes()); // liquidity_usd
        v.extend_from_slice(&111i64.to_le_bytes()); // source_ts
        v.extend_from_slice(&222i64.to_le_bytes()); // publish_ts
        v.extend_from_slice(&333u64.to_le_bytes()); // last_update_slot
        v.push(254); // bump
        v
    }

    #[test]
    fn p3_feed_decodes_every_field_in_order() {
        let feed = Feed::decode(&sample_feed_bytes()).unwrap();
        assert_eq!(feed.publisher_id, [0x11; 32]);
        assert_eq!(feed.feed_id, [0x22; 32]);
        assert_eq!(feed.current_key, [0x33; WOTS_KEY_LEN]);
        assert_eq!(feed.seq, 9);
        assert_eq!(feed.price, -5);
        assert_eq!(feed.expo, -6);
        assert_eq!(feed.liquidity_usd, 1_234);
        assert_eq!(feed.source_ts, 111);
        assert_eq!(feed.publish_ts, 222);
        assert_eq!(feed.last_update_slot, 333);
        assert_eq!(feed.bump, 254);
    }

    #[test]
    fn p4_feed_account_length_matches_the_program() {
        // 8 + InitSpace. If the program adds a field this fails here rather
        // than decoding a shifted `seq` and signing at the wrong position.
        assert_eq!(FEED_ACCOUNT_LEN, 166);
        assert_eq!(sample_feed_bytes().len(), FEED_ACCOUNT_LEN);
    }

    #[test]
    fn p5_a_wrong_account_is_refused_not_misread() {
        // Truncated.
        assert_eq!(
            Feed::decode(&[0u8; 32]),
            Err(DecodeError::Length { got: 32 })
        );
        // Right size, wrong program or wrong account type.
        let mut wrong = sample_feed_bytes();
        wrong[0] ^= 0xFF;
        let mut expected = FEED_DISCRIMINATOR;
        expected[0] ^= 0xFF;
        assert_eq!(
            Feed::decode(&wrong),
            Err(DecodeError::Discriminator { got: expected })
        );
    }
}

#[cfg(test)]
mod vault_tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn anchor_discriminator(preimage: &str) -> [u8; 8] {
        let digest = Sha256::digest(preimage.as_bytes());
        let mut out = [0u8; 8];
        out.copy_from_slice(&digest[..8]);
        out
    }

    #[test]
    fn p6_every_vault_discriminator_matches_anchors_rule() {
        // Same reasoning as p1: a rename in the program must fail here rather
        // than produce a transaction the chain rejects as unknown.
        for (name, expected) in [
            ("global:open_vault", OPEN_VAULT_DISCRIMINATOR),
            ("global:deposit", DEPOSIT_DISCRIMINATOR),
            ("global:withdraw_pq", WITHDRAW_PQ_DISCRIMINATOR),
            ("global:withdraw_ed25519", WITHDRAW_ED25519_DISCRIMINATOR),
            ("global:lockdown", LOCKDOWN_DISCRIMINATOR),
            ("account:Vault", VAULT_DISCRIMINATOR),
        ] {
            assert_eq!(anchor_discriminator(name), expected, "{name}");
        }
    }

    #[test]
    fn p7_vault_instruction_sizes_match_the_measured_transactions() {
        // V10 measured withdraw_pq at 914 bytes of data and lockdown at 906.
        assert_eq!(WITHDRAW_PQ_DATA_LEN, 914);
        assert_eq!(LOCKDOWN_DATA_LEN, 906);
        assert_eq!(
            encode_withdraw_pq(3, 1_000, &[0xAB; WOTS_KEY_LEN], &[0xCD; WOTS_SIG_LEN]).len(),
            914
        );
        assert_eq!(
            encode_lockdown(3, &[0xAB; WOTS_KEY_LEN], &[0xCD; WOTS_SIG_LEN]).len(),
            906
        );
        // lockdown has no amount, which is the 8-byte difference.
        assert_eq!(WITHDRAW_PQ_DATA_LEN - LOCKDOWN_DATA_LEN, 8);
    }

    fn sample_vault_bytes(mode: u8) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&VAULT_DISCRIMINATOR);
        v.extend_from_slice(&[0x33; WOTS_KEY_LEN]); // current_key
        v.extend_from_slice(&4u64.to_le_bytes()); // seq
        v.push(mode);
        v.extend_from_slice(&[0x44; 32]); // owner
        v.extend_from_slice(&[0x55; 32]); // feed
        v.extend_from_slice(&100_000_000u64.to_le_bytes()); // daily limit
        v.extend_from_slice(&20_000i64.to_le_bytes()); // window_day
        v.extend_from_slice(&30_000_000u64.to_le_bytes()); // spent
        v.push(253); // bump
        v
    }

    #[test]
    fn p8_vault_decodes_every_field_in_order() {
        assert_eq!(VAULT_ACCOUNT_LEN, 147);
        let v = Vault::decode(&sample_vault_bytes(0)).unwrap();
        assert_eq!(v.current_key, [0x33; WOTS_KEY_LEN]);
        assert_eq!(v.seq, 4);
        assert_eq!(v.mode, VaultMode::Hybrid);
        assert_eq!(v.owner_ed25519, [0x44; 32]);
        assert_eq!(v.feed, [0x55; 32]);
        assert_eq!(v.daily_limit_usd_e6, 100_000_000);
        assert_eq!(v.window_day, 20_000);
        assert_eq!(v.spent_usd_e6, 30_000_000);
        assert_eq!(v.bump, 253);
        assert_eq!(
            Vault::decode(&sample_vault_bytes(1)).unwrap().mode,
            VaultMode::PqOnly
        );
    }

    #[test]
    fn p9_an_unknown_mode_is_refused_rather_than_assumed_hybrid() {
        // Defaulting to Hybrid would present a locked-down vault as having a
        // live hot key, which is the one wrong answer here.
        assert_eq!(
            Vault::decode(&sample_vault_bytes(2)),
            Err(DecodeError::UnknownMode { got: 2 })
        );
    }

    #[test]
    fn p10_remaining_allowance_matches_the_on_chain_rule() {
        let v = Vault::decode(&sample_vault_bytes(0)).unwrap();
        let same_day = 20_000 * 86_400;
        // $100 limit, $30 spent -> $70 left.
        assert_eq!(v.remaining_usd_e6(same_day), 70_000_000);
        // A new day restores the whole allowance without a write.
        assert_eq!(v.remaining_usd_e6(same_day + 86_400), 100_000_000);
        // And it never goes negative if spending somehow exceeded the limit.
        let mut over = v.clone();
        over.spent_usd_e6 = u64::MAX;
        assert_eq!(over.remaining_usd_e6(same_day), 0);
    }
}
