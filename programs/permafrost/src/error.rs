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
}
