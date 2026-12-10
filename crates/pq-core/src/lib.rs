//! Canonical signed byte layouts for Permafrost.
//!
//! # Why this crate exists
//!
//! Every byte that is covered by a signature is defined here and **only** here.
//! The on-chain program, the oracle publisher and the browser (through WASM) all
//! build their messages with these functions, so the signer and the verifier
//! cannot disagree about the layout.
//!
//! # Digest
//!
//! `solana-winternitz` verifies a caller-supplied 32-byte digest. We use
//! Keccak-256 over the canonical bytes, matching the hash family the signature
//! scheme itself uses. `solana-keccak-hasher` resolves to the `sol_keccak256`
//! syscall on-chain and to `sha3` off-chain, so the digest is identical in both.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod kdf;
pub mod price;

pub use kdf::{
    derive_salt, derive_wots_material, seed_from_recovery_entropy, WotsMaterial,
    RECOVERY_ENTROPY_LEN, SEED_LEN,
};
pub use price::{parse_decimal_price, PriceParseError};

/// Length of a `solana-winternitz` verifying key (41 bytes).
pub const WOTS_KEY_LEN: usize = solana_winternitz::PUBLIC_KEY_LEN;
/// Length of a `solana-winternitz` signature (849 bytes).
pub const WOTS_SIG_LEN: usize = solana_winternitz::SIGNATURE_LEN;
/// Digest length consumed by `solana-winternitz` verification (32 bytes).
pub const DIGEST_LEN: usize = solana_winternitz::MESSAGE_LEN;

// These are the sizes every signed layout and the on-chain account are built
// from. If a crate upgrade changes any of them, fail here at compile time
// rather than silently producing messages the verifier cannot parse.
const _: () = {
    assert!(WOTS_KEY_LEN == 41);
    assert!(WOTS_SIG_LEN == 849);
    assert!(DIGEST_LEN == 32);
};

/// Domain tag for price updates, zero-padded to 32 bytes.
pub const DOMAIN_PRICE: &[u8] = b"PERMAFROST:PRICE:v1";
/// Domain tag for vault actions, zero-padded to 32 bytes.
pub const DOMAIN_VAULT: &[u8] = b"PERMAFROST:VAULT:v1";
/// Domain tag for [`feed_id_from_label`]. Not zero-padded: it is hashed, not
/// embedded in a message.
pub const DOMAIN_FEED_ID: &[u8] = b"PERMAFROST:FEED-ID:v1";

/// Oldest a feed may be and still authorise a hot-path withdrawal.
pub const MAX_STALENESS_SECS: i64 = 180;
/// How far ahead of the on-chain clock a publisher timestamp may be.
pub const MAX_FUTURE_SKEW_SECS: i64 = 30;
/// Inclusive bounds on the price exponent.
pub const EXPO_MIN: i32 = -18;
/// Inclusive bounds on the price exponent.
pub const EXPO_MAX: i32 = 0;

/// Vault action discriminants. These are covered by the signature, so a
/// signature for one action can never be replayed as another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VaultActionKind {
    /// Move lamports out of the vault to a destination.
    WithdrawSol = 0,
    /// Flip the vault to PQ-only. One-way.
    Lockdown = 1,
    /// Replace the Ed25519 hot key.
    RotateOwner = 2,
}

impl VaultActionKind {
    /// Decode a wire discriminant.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::WithdrawSol),
            1 => Some(Self::Lockdown),
            2 => Some(Self::RotateOwner),
            _ => None,
        }
    }
}

const fn padded_tag(tag: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < tag.len() {
        out[i] = tag[i];
        i += 1;
    }
    out
}

/// Byte length of the canonical price-update message.
pub const PRICE_MSG_LEN: usize = 32 + 32 + 32 + 8 + 8 + 4 + 8 + 8 + 8 + WOTS_KEY_LEN;
/// Byte length of the canonical vault-action message.
pub const VAULT_MSG_LEN: usize = 32 + 32 + 32 + 8 + 1 + 8 + 32 + WOTS_KEY_LEN;

/// Fields of a price update that are covered by the signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceUpdate<'a> {
    /// Address of the program that will verify this message.
    pub program_id: &'a [u8; 32],
    /// Address of the feed account being updated.
    pub feed: &'a [u8; 32],
    /// Key position. Equals the feed's on-chain `seq`.
    pub seq: u64,
    /// Price mantissa.
    pub price: i64,
    /// Base-10 exponent applied to `price`.
    pub expo: i32,
    /// Pool liquidity in whole USD, or 0 when not applicable.
    pub liquidity_usd: u64,
    /// CoinGecko's `last_updated_at`.
    pub source_ts: i64,
    /// Publisher clock at signing time.
    pub publish_ts: i64,
    /// Verifying key for position `seq + 1`.
    pub next_key: &'a [u8; WOTS_KEY_LEN],
}

/// Fields of a vault action that are covered by the signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultAction<'a> {
    /// Address of the program that will verify this message.
    pub program_id: &'a [u8; 32],
    /// Address of the vault account.
    pub vault: &'a [u8; 32],
    /// Key position. Equals the vault's on-chain `seq`.
    pub seq: u64,
    /// Which action is authorised.
    pub action: VaultActionKind,
    /// Lamports to move, or 0 when not applicable.
    pub amount: u64,
    /// Destination address, or all zeros when not applicable.
    pub destination: &'a [u8; 32],
    /// Verifying key for position `seq + 1`.
    pub next_key: &'a [u8; WOTS_KEY_LEN],
}

/// Append-only cursor so field order is written exactly once per layout.
struct Writer<const N: usize> {
    buf: [u8; N],
    at: usize,
}

impl<const N: usize> Writer<N> {
    const fn new() -> Self {
        Self {
            buf: [0u8; N],
            at: 0,
        }
    }
    fn put(&mut self, bytes: &[u8]) {
        self.buf[self.at..self.at + bytes.len()].copy_from_slice(bytes);
        self.at += bytes.len();
    }
    fn finish(self) -> [u8; N] {
        debug_assert!(self.at == N, "canonical layout length mismatch");
        self.buf
    }
}

impl PriceUpdate<'_> {
    /// Canonical signed bytes. Little-endian, fixed width, no padding between fields.
    pub fn canonical_bytes(&self) -> [u8; PRICE_MSG_LEN] {
        let mut w = Writer::<PRICE_MSG_LEN>::new();
        w.put(&padded_tag(DOMAIN_PRICE));
        w.put(self.program_id);
        w.put(self.feed);
        w.put(&self.seq.to_le_bytes());
        w.put(&self.price.to_le_bytes());
        w.put(&self.expo.to_le_bytes());
        w.put(&self.liquidity_usd.to_le_bytes());
        w.put(&self.source_ts.to_le_bytes());
        w.put(&self.publish_ts.to_le_bytes());
        w.put(self.next_key);
        w.finish()
    }

    /// Keccak-256 of [`Self::canonical_bytes`]. This is what gets signed.
    pub fn digest(&self) -> [u8; DIGEST_LEN] {
        solana_keccak_hasher::hash(&self.canonical_bytes()).to_bytes()
    }
}

impl VaultAction<'_> {
    /// Canonical signed bytes. Little-endian, fixed width, no padding between fields.
    pub fn canonical_bytes(&self) -> [u8; VAULT_MSG_LEN] {
        let mut w = Writer::<VAULT_MSG_LEN>::new();
        w.put(&padded_tag(DOMAIN_VAULT));
        w.put(self.program_id);
        w.put(self.vault);
        w.put(&self.seq.to_le_bytes());
        w.put(&[self.action as u8]);
        w.put(&self.amount.to_le_bytes());
        w.put(self.destination);
        w.put(self.next_key);
        w.finish()
    }

    /// Keccak-256 of [`Self::canonical_bytes`]. This is what gets signed.
    pub fn digest(&self) -> [u8; DIGEST_LEN] {
        solana_keccak_hasher::hash(&self.canonical_bytes()).to_bytes()
    }
}

/// Keccak-256, the project's one hash.
///
/// Exposed so no other crate has to pick a hasher: the browser must compute the
/// same digest the program verifies, and `solana-keccak-hasher` is the only
/// implementation that is the `sol_keccak256` syscall on-chain and `sha3`
/// everywhere else.
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    solana_keccak_hasher::hash(data).to_bytes()
}

/// A [`PriceUpdate`] read back from its canonical bytes.
///
/// Owned, so it needs no lifetime and works in `no_std` without allocating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedPriceUpdate {
    pub program_id: [u8; 32],
    pub feed: [u8; 32],
    pub seq: u64,
    pub price: i64,
    pub expo: i32,
    pub liquidity_usd: u64,
    pub source_ts: i64,
    pub publish_ts: i64,
    pub next_key: [u8; WOTS_KEY_LEN],
}

/// Why a canonical price payload could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Not exactly [`PRICE_MSG_LEN`] bytes.
    WrongLength,
    /// The leading 32 bytes are not the zero-padded [`DOMAIN_PRICE`] tag.
    WrongDomain,
}

/// Read a canonical price payload.
///
/// The decoder lives beside the encoder on purpose: this crate is the single
/// definition of the layout, so a field that moves can only move in both
/// directions at once. `p0_decode_round_trips` is what enforces that.
///
/// Callers that received a payload over the wire get every signed field from
/// the signed bytes themselves, rather than from fields alongside them that
/// could disagree.
pub fn decode_price_update(bytes: &[u8]) -> Result<DecodedPriceUpdate, DecodeError> {
    if bytes.len() != PRICE_MSG_LEN {
        return Err(DecodeError::WrongLength);
    }
    if bytes[..32] != padded_tag(DOMAIN_PRICE) {
        return Err(DecodeError::WrongDomain);
    }
    let mut r = Reader { buf: bytes, at: 32 };
    Ok(DecodedPriceUpdate {
        program_id: r.take32(),
        feed: r.take32(),
        seq: u64::from_le_bytes(r.take()),
        price: i64::from_le_bytes(r.take()),
        expo: i32::from_le_bytes(r.take()),
        liquidity_usd: u64::from_le_bytes(r.take()),
        source_ts: i64::from_le_bytes(r.take()),
        publish_ts: i64::from_le_bytes(r.take()),
        next_key: r.take(),
    })
}

/// Mirror of [`Writer`], so the read order is written once per layout too.
struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        out.copy_from_slice(&self.buf[self.at..self.at + N]);
        self.at += N;
        out
    }
    fn take32(&mut self) -> [u8; 32] {
        self.take::<32>()
    }
}

/// Address derivation for a feed account, hashed into its PDA seed.
///
/// `key0` is included deliberately. Without it, anyone could front-run
/// `init_feed` for a known `(publisher_id, feed_id)` pair and seize the address
/// with a key they control. Because the first key is part of the address, a
/// front-runner only ever creates a different, unused account.
pub fn feed_seed_hash(
    publisher_id: &[u8; 32],
    feed_id: &[u8; 32],
    key0: &[u8; WOTS_KEY_LEN],
) -> [u8; 32] {
    solana_keccak_hasher::hashv(&[&publisher_id[..], &feed_id[..], &key0[..]]).to_bytes()
}

/// `Feed.publisher_id`: Keccak-256 of the publisher's ML-DSA-65 verifying key.
///
/// Three parties compute this independently — the publisher when it creates a
/// feed, the program when it stores it, and the browser when it checks an
/// attestation against the key it was served — so it lives here rather than
/// being spelled out in each. `gates/g2-mldsa` asserts that the JS side agrees
/// byte for byte.
///
/// Takes a slice, not `[u8; 1952]`: the caller holds the key in whatever form
/// its ML-DSA library hands back, and an array would force a copy for nothing.
pub fn publisher_id(ml_dsa_public_key: &[u8]) -> [u8; 32] {
    solana_keccak_hasher::hash(ml_dsa_public_key).to_bytes()
}

/// `feed_id` for a human label such as `"SOL/USD"`.
///
/// The publisher derives this when it signs, `scripts/init-feeds` derives it
/// when it creates the account, and the frontend derives it to find a feed by
/// name. Deriving it from the label keeps it stable across restarts and legible
/// in logs, with no registry to keep in sync.
///
/// Domain-separated so it cannot collide with [`feed_seed_hash`] or
/// [`publisher_id`], which also produce 32 bytes from Keccak.
pub fn feed_id_from_label(label: &str) -> [u8; 32] {
    solana_keccak_hasher::hashv(&[DOMAIN_FEED_ID, label.as_bytes()]).to_bytes()
}

/// Vault PDA seed hash: `keccak256(key0 ‖ owner ‖ feed ‖ daily_limit_usd_e6)`.
///
/// Every policy field is in the seed, so a front-runner cannot open "your"
/// vault with a feed they control or a zero limit — they can only create a
/// different vault at a different address. Same reasoning as
/// [`feed_seed_hash`], applied to policy rather than to a key.
pub fn vault_seed_hash(
    key0: &[u8; WOTS_KEY_LEN],
    owner_ed25519: &[u8; 32],
    feed: &[u8; 32],
    daily_limit_usd_e6: u64,
) -> [u8; 32] {
    solana_keccak_hasher::hashv(&[
        &key0[..],
        &owner_ed25519[..],
        &feed[..],
        &daily_limit_usd_e6.to_le_bytes(),
    ])
    .to_bytes()
}

/// Why a USD conversion failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsdMathError {
    /// `price` was not positive, or `expo` was out of range.
    InvalidPrice,
    /// The intermediate product or the result did not fit.
    Overflow,
}

impl core::fmt::Display for UsdMathError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InvalidPrice => "price must be positive with an in-range exponent",
            Self::Overflow => "USD conversion overflowed",
        })
    }
}

impl core::error::Error for UsdMathError {}

/// USD value of `lamports` at `(price, expo)`, scaled by 1e6, **rounded up**.
///
/// `usd_e6 = ceil(lamports × price × 10^(expo+6) / 1e9)`
///
/// Rounded up on purpose: this figure is charged against the hot key's daily
/// allowance, and rounding down would let a stream of tiny withdrawals each
/// cost zero and drain the vault without ever touching the cap.
///
/// All arithmetic is checked `u128`. The widest intermediate is roughly
/// `6e17 lamports × 1e9 mantissa × 1e6`, about `6e32`, well inside `u128`.
pub fn usd_e6_for_lamports(lamports: u64, price: i64, expo: i32) -> Result<u64, UsdMathError> {
    if price <= 0 || !(EXPO_MIN..=EXPO_MAX).contains(&expo) {
        return Err(UsdMathError::InvalidPrice);
    }
    let lamports = u128::from(lamports);
    let price = u128::try_from(price).map_err(|_| UsdMathError::InvalidPrice)?;
    let product = lamports.checked_mul(price).ok_or(UsdMathError::Overflow)?;

    // `expo + 6` decides which side of the fraction the power of ten lands on.
    // `expo` is at most 0 and at least -18, so the shift is within 10^12.
    let shift = expo + 6;
    let (numerator, denominator) = if shift >= 0 {
        let factor = 10u128
            .checked_pow(shift as u32)
            .ok_or(UsdMathError::Overflow)?;
        (
            product.checked_mul(factor).ok_or(UsdMathError::Overflow)?,
            1_000_000_000u128,
        )
    } else {
        let factor = 10u128
            .checked_pow(shift.unsigned_abs())
            .ok_or(UsdMathError::Overflow)?;
        (
            product,
            factor
                .checked_mul(1_000_000_000)
                .ok_or(UsdMathError::Overflow)?,
        )
    };

    // Ceiling division without a branch on the remainder.
    let usd_e6 = numerator
        .checked_add(denominator - 1)
        .ok_or(UsdMathError::Overflow)?
        / denominator;
    u64::try_from(usd_e6).map_err(|_| UsdMathError::Overflow)
}

#[cfg(test)]
mod decode_tests {
    use super::*;

    #[test]
    fn p0_decode_round_trips() {
        let next_key = [0xabu8; WOTS_KEY_LEN];
        let update = PriceUpdate {
            program_id: &[1u8; 32],
            feed: &[2u8; 32],
            seq: 8,
            price: 6_287,
            expo: -2,
            liquidity_usd: 4_367_414,
            source_ts: 1_796_829_177,
            publish_ts: 1_796_829_201,
            next_key: &next_key,
        };
        let decoded = decode_price_update(&update.canonical_bytes()).unwrap();
        // Every field, so a decoder that silently read two of them from the
        // same offset could not pass.
        assert_eq!(decoded.program_id, [1u8; 32]);
        assert_eq!(decoded.feed, [2u8; 32]);
        assert_eq!(decoded.seq, 8);
        assert_eq!(decoded.price, 6_287);
        assert_eq!(decoded.expo, -2);
        assert_eq!(decoded.liquidity_usd, 4_367_414);
        assert_eq!(decoded.source_ts, 1_796_829_177);
        assert_eq!(decoded.publish_ts, 1_796_829_201);
        assert_eq!(decoded.next_key, next_key);
    }

    #[test]
    fn p1_negative_exponent_and_large_values_survive() {
        let next_key = [0u8; WOTS_KEY_LEN];
        let update = PriceUpdate {
            program_id: &[0u8; 32],
            feed: &[0u8; 32],
            seq: u64::MAX,
            price: i64::MAX,
            expo: EXPO_MIN,
            liquidity_usd: u64::MAX,
            source_ts: i64::MIN,
            publish_ts: 0,
            next_key: &next_key,
        };
        let d = decode_price_update(&update.canonical_bytes()).unwrap();
        assert_eq!((d.seq, d.price, d.expo), (u64::MAX, i64::MAX, EXPO_MIN));
        assert_eq!((d.liquidity_usd, d.source_ts), (u64::MAX, i64::MIN));
    }

    #[test]
    fn p2_a_payload_from_another_domain_is_refused() {
        // A vault action is the same shape family; decoding one as a price
        // would hand a caller plausible nonsense.
        let next_key = [0u8; WOTS_KEY_LEN];
        let action = VaultAction {
            program_id: &[0u8; 32],
            vault: &[0u8; 32],
            seq: 0,
            action: VaultActionKind::WithdrawSol,
            amount: 0,
            destination: &[0u8; 32],
            next_key: &next_key,
        };
        let bytes = action.canonical_bytes();
        assert_eq!(
            decode_price_update(&bytes[..PRICE_MSG_LEN]),
            Err(DecodeError::WrongDomain)
        );
        assert_eq!(decode_price_update(&[]), Err(DecodeError::WrongLength));
        assert_eq!(
            decode_price_update(&[0u8; PRICE_MSG_LEN + 1]),
            Err(DecodeError::WrongLength)
        );
    }
}
