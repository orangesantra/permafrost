//! Permafrost oracle publisher.
//!
//! Reads prices from CoinGecko, signs them with a one-time Winternitz key plus
//! an ML-DSA attestation, and submits `update_price`.
//!
//! The modules are deliberately split so the parts that can be tested without a
//! network or a validator are testable without one: [`config`] and [`sanity`]
//! are pure, and [`coingecko`] parses captured responses in its tests.

pub mod api;
pub mod chain;
pub mod coingecko;
pub mod config;
pub mod program;
pub mod publish;
pub mod rpc;
pub mod sanity;
pub mod signer;
pub mod state;
pub mod vault_cli;
