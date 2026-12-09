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
    #[error("account discriminator {got:02x?} is not a Feed; wrong address or wrong program")]
    Discriminator { got: [u8; 8] },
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
