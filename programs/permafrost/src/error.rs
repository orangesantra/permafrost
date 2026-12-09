//! Program error codes.

use anchor_lang::prelude::*;

#[error_code]
pub enum PermafrostError {
    #[msg("seq does not match the account's expected next position")]
    InvalidSeq,
    #[msg("Winternitz signature did not verify against the stored key")]
    InvalidSignature,
    #[msg("stored verifying key or supplied signature is malformed")]
    MalformedKeyOrSignature,
    #[msg("price must be positive")]
    InvalidPrice,
    #[msg("exponent outside the permitted range")]
    InvalidExpo,
    #[msg("publish timestamp did not advance")]
    NonMonotonicPrice,
    #[msg("publish timestamp is too far in the future")]
    FuturePrice,
    #[msg("source timestamp is newer than the publish timestamp")]
    InvalidSourceTs,

    // --- vault ---
    #[msg("amount must be greater than zero")]
    ZeroAmount,
    #[msg("the feed supplied does not match the one this vault was opened with")]
    WrongFeed,
    #[msg("vault is in PqOnly mode; the Ed25519 path is permanently disabled")]
    VaultLocked,
    #[msg("signer is not this vault's Ed25519 owner")]
    NotOwner,
    #[msg("this vault has no Ed25519 owner")]
    NoOwner,
    #[msg("withdrawal would exceed the daily USD allowance")]
    DailyLimitExceeded,
    #[msg("feed price is too old to authorise a withdrawal")]
    StalePrice,
    #[msg("withdrawal would leave the vault below its rent-exempt minimum")]
    RentFloor,
    #[msg("checked arithmetic overflowed")]
    MathOverflow,
    #[msg("signed action kind does not match the instruction")]
    InvalidAction,
    #[msg("destination in the signed message does not match the account supplied")]
    WrongDestination,
}
