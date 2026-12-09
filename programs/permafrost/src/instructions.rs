//! Instruction handlers.

pub mod deposit;
pub mod init_feed;
pub mod lockdown;
pub mod open_vault;
pub mod update_price;
pub mod withdraw_ed25519;
pub mod withdraw_pq;

pub use deposit::*;
pub use init_feed::*;
pub use lockdown::*;
pub use open_vault::*;
pub use update_price::*;
pub use withdraw_ed25519::*;
pub use withdraw_pq::*;
