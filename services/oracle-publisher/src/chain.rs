//! Transaction building and submission.
//!
//! Account lists are fixed by the transaction-size budget, not by taste.
//! `update_price` carries a 849-byte signature and a 41-byte key, which puts
//! the transaction at 1,185 of the 1,232-byte packet limit. Each extra account
//! key costs 33 bytes, so there is room for one and no more (`CLAUDE.md` rule
//! 4). Adding an account here fails at runtime, not at compile time.

use pq_core::{WOTS_KEY_LEN, WOTS_SIG_LEN};
use solana_hash::Hash;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::{Message, VersionedMessage};
use solana_pubkey::Pubkey;
use solana_signer::Signer as _;
use solana_transaction::versioned::VersionedTransaction;

use crate::{
    program::{self, UpdatePriceArgs},
    rpc,
};

/// PDA seed prefix, matching `programs/permafrost/src/constants.rs`.
pub const FEED_SEED: &[u8] = b"feed";

/// Requested compute limit. Verification measured at 34,319 CU; this leaves
/// generous headroom while staying far below the 200,000 default, so the
/// scheduler can pack more of these per block.
pub const COMPUTE_UNIT_LIMIT: u32 = 60_000;

/// The 1,232-byte packet limit. Asserted before every submission.
pub const MAX_TX_BYTES: usize = 1232;

/// The System Program, needed by `open_vault` and `deposit`.
pub const SYSTEM_PROGRAM: Pubkey = solana_pubkey::pubkey!("11111111111111111111111111111111");

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("reading {path}: {source}")]
    ReadKeypair {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not a 64-byte Solana keypair JSON array")]
    MalformedKeypair { path: String },
    #[error("{0} is not a base58 address")]
    BadAddress(String),
    #[error(
        "transaction is {got} bytes, over the {MAX_TX_BYTES}-byte packet limit. \
         An account or argument was added without a size budget (CLAUDE.md rule 4)."
    )]
    TooLarge { got: usize },
    #[error(transparent)]
    Rpc(#[from] rpc::Error),
    #[error("feed account {address} is owned by {owner}, not the program {expected}")]
    WrongOwner {
        address: String,
        owner: String,
        expected: String,
    },
    #[error(transparent)]
    Decode(#[from] program::DecodeError),
    #[error("signing the transaction: {source}")]
    Signing {
        #[source]
        source: solana_signer::SignerError,
    },
}

/// Load the fee payer from a 64-byte keypair JSON file.
///
/// Only the fee payer is Ed25519 here. It cannot forge a price or move vault
/// funds — the signed message binds all of that — so its blast radius is the
/// SOL it holds.
pub fn load_keypair(path: &str) -> Result<Keypair, Error> {
    let text = std::fs::read_to_string(path).map_err(|source| Error::ReadKeypair {
        path: path.to_string(),
        source,
    })?;
    parse_keypair(&text, path)
}

/// Load the fee payer, preferring `RELAYER_KEYPAIR_JSON` over a file path.
///
/// A hosted publisher is handed environment variables, not files, and writing
/// the secret to disk at boot just to read it back puts it somewhere it did
/// not need to be. The variable holds the same 64-byte JSON array the file
/// does.
///
/// The file path stays the default so nothing local changes. Neither branch
/// ever logs the value — the error names the *source*, never its contents.
pub fn load_payer(path: &str) -> Result<Keypair, Error> {
    match std::env::var("RELAYER_KEYPAIR_JSON") {
        Ok(text) if !text.trim().is_empty() => parse_keypair(&text, "RELAYER_KEYPAIR_JSON"),
        _ => load_keypair(path),
    }
}

/// Parse a 64-byte Solana keypair JSON array.
///
/// `source` names where the text came from, for the error only.
fn parse_keypair(text: &str, source: &str) -> Result<Keypair, Error> {
    let bytes: Vec<u8> =
        serde_json::from_str(text.trim()).map_err(|_| Error::MalformedKeypair {
            path: source.to_string(),
        })?;
    Keypair::try_from(&bytes[..]).map_err(|_| Error::MalformedKeypair {
        path: source.to_string(),
    })
}

pub fn parse_pubkey(s: &str) -> Result<Pubkey, Error> {
    s.parse().map_err(|_| Error::BadAddress(s.to_string()))
}

/// The feed's address.
///
/// `key0` is in the seed deliberately: without it, anyone could front-run
/// `init_feed` for a known `(publisher_id, feed_id)` and seize the address with
/// a key they control. Because the first key is part of the address, a
/// front-runner only ever creates a different, unused account.
pub fn feed_address(
    program_id: &Pubkey,
    publisher_id: &[u8; 32],
    feed_id: &[u8; 32],
    key0: &[u8; WOTS_KEY_LEN],
) -> (Pubkey, u8) {
    let hash = pq_core::feed_seed_hash(publisher_id, feed_id, key0);
    // `derive_program_address` replaced `find_program_address`; it searches
    // bumps downward from 255 exactly as Anchor's `bump` does, and returns None
    // only if every bump lands on the curve, which cannot happen in practice.
    Pubkey::derive_program_address(&[FEED_SEED, &hash], program_id)
        .expect("a valid bump exists for these seeds")
}

fn compute_budget_ix(units: u32) -> Instruction {
    // The ComputeBudget program takes no accounts.
    Instruction {
        program_id: solana_pubkey::pubkey!("ComputeBudget111111111111111111111111111111"),
        accounts: vec![],
        data: rpc::compute_unit_limit_data(units),
    }
}

/// Build the `update_price` transaction.
///
/// Exactly two instructions and exactly one account key beyond the fee payer
/// and the two program ids.
#[allow(clippy::too_many_arguments)]
pub fn update_price_tx(
    program_id: &Pubkey,
    feed: &Pubkey,
    payer: &Keypair,
    blockhash: Hash,
    seq: u64,
    price: i64,
    expo: i32,
    liquidity_usd: u64,
    source_ts: i64,
    publish_ts: i64,
    next_key: &[u8; WOTS_KEY_LEN],
    signature: &[u8; WOTS_SIG_LEN],
) -> Result<(VersionedTransaction, usize), Error> {
    let data = UpdatePriceArgs {
        seq,
        price,
        expo,
        liquidity_usd,
        source_ts,
        publish_ts,
        next_key,
        signature,
    }
    .encode();

    let update = Instruction {
        program_id: *program_id,
        accounts: vec![AccountMeta::new(*feed, false)],
        data,
    };
    let message = Message::new_with_blockhash(
        &[compute_budget_ix(COMPUTE_UNIT_LIMIT), update],
        Some(&payer.pubkey()),
        &blockhash,
    );
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(message), &[payer])
        .expect("the fee payer is the only required signer");
    let wire = bincode::serialize(&tx).expect("transaction serialises");
    // Checked here rather than discovered as a dropped packet.
    if wire.len() > MAX_TX_BYTES {
        return Err(Error::TooLarge { got: wire.len() });
    }
    Ok((tx, wire.len()))
}

/// Build the `init_feed` transaction.
pub fn init_feed_tx(
    program_id: &Pubkey,
    feed: &Pubkey,
    payer: &Keypair,
    blockhash: Hash,
    publisher_id: &[u8; 32],
    feed_id: &[u8; 32],
    key0: &[u8; WOTS_KEY_LEN],
) -> Result<(VersionedTransaction, usize), Error> {
    let init = Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new(*feed, false),
            AccountMeta::new_readonly(
                solana_pubkey::pubkey!("11111111111111111111111111111111"),
                false,
            ),
        ],
        data: program::encode_init_feed(publisher_id, feed_id, key0),
    };
    let message = Message::new_with_blockhash(&[init], Some(&payer.pubkey()), &blockhash);
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(message), &[payer])
        .expect("the fee payer is the only required signer");
    let wire = bincode::serialize(&tx).expect("transaction serialises");
    if wire.len() > MAX_TX_BYTES {
        return Err(Error::TooLarge { got: wire.len() });
    }
    Ok((tx, wire.len()))
}

/// Read a feed, confirming the account really belongs to the program.
pub async fn read_feed(
    rpc: &rpc::Rpc,
    program_id: &Pubkey,
    feed: &Pubkey,
) -> Result<program::Feed, Error> {
    let address = feed.to_string();
    let account = rpc.account(&address).await?;
    let expected = program_id.to_string();
    // A wrong-program account of the right size would decode to a plausible
    // `seq`, and signing at the wrong position is unrecoverable.
    if account.owner != expected {
        return Err(Error::WrongOwner {
            address,
            owner: account.owner,
            expected,
        });
    }
    Ok(program::Feed::decode(&account.data)?)
}

pub fn serialize(tx: &VersionedTransaction) -> Vec<u8> {
    bincode::serialize(tx).expect("transaction serialises")
}

// ---------------------------------------------------------------------------
// Vault
// ---------------------------------------------------------------------------

/// PDA seed prefix, matching `programs/permafrost/src/constants.rs`.
pub const VAULT_SEED: &[u8] = b"vault";

/// The vault's address.
///
/// Every policy field is in the seed, so a front-runner cannot open this
/// address with a feed they control or a different allowance — they can only
/// create a different vault somewhere else.
pub fn vault_address(
    program_id: &Pubkey,
    key0: &[u8; WOTS_KEY_LEN],
    owner_ed25519: &Pubkey,
    feed: &Pubkey,
    daily_limit_usd_e6: u64,
) -> (Pubkey, u8) {
    let hash = pq_core::vault_seed_hash(
        key0,
        &owner_ed25519.to_bytes(),
        &feed.to_bytes(),
        daily_limit_usd_e6,
    );
    Pubkey::derive_program_address(&[VAULT_SEED, &hash], program_id)
        .expect("a valid bump exists for these seeds")
}

fn finish(
    instructions: &[Instruction],
    payer: &Keypair,
    blockhash: Hash,
    extra: Option<&Keypair>,
) -> Result<(VersionedTransaction, usize), Error> {
    let message = Message::new_with_blockhash(instructions, Some(&payer.pubkey()), &blockhash);
    // Deduplicate: the vault owner is often also the fee payer, and passing the
    // same keypair twice is rejected with `TooManySigners` rather than ignored.
    let second = extra.filter(|k| k.pubkey() != payer.pubkey());
    let tx = match second {
        None => VersionedTransaction::try_new(VersionedMessage::Legacy(message), &[payer]),
        Some(second) => {
            VersionedTransaction::try_new(VersionedMessage::Legacy(message), &[payer, second])
        }
    }
    .map_err(|source| Error::Signing { source })?;
    let wire = bincode::serialize(&tx).expect("transaction serialises");
    if wire.len() > MAX_TX_BYTES {
        return Err(Error::TooLarge { got: wire.len() });
    }
    Ok((tx, wire.len()))
}

#[allow(clippy::too_many_arguments)]
pub fn open_vault_tx(
    program_id: &Pubkey,
    vault: &Pubkey,
    feed: &Pubkey,
    payer: &Keypair,
    blockhash: Hash,
    key0: &[u8; WOTS_KEY_LEN],
    owner_ed25519: &Pubkey,
    daily_limit_usd_e6: u64,
) -> Result<(VersionedTransaction, usize), Error> {
    let ix = Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new(payer.pubkey(), true),
            AccountMeta::new(*vault, false),
            AccountMeta::new_readonly(*feed, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
        ],
        data: program::encode_open_vault(key0, &owner_ed25519.to_bytes(), daily_limit_usd_e6),
    };
    finish(&[ix], payer, blockhash, None)
}

pub fn deposit_tx(
    program_id: &Pubkey,
    vault: &Pubkey,
    depositor: &Keypair,
    blockhash: Hash,
    amount: u64,
) -> Result<(VersionedTransaction, usize), Error> {
    let ix = Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new(depositor.pubkey(), true),
            AccountMeta::new(*vault, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
        ],
        data: program::encode_deposit(amount),
    };
    finish(&[ix], depositor, blockhash, None)
}

/// `withdraw_pq`. Two accounts and no more — see [`MAX_TX_BYTES`].
#[allow(clippy::too_many_arguments)]
pub fn withdraw_pq_tx(
    program_id: &Pubkey,
    vault: &Pubkey,
    destination: &Pubkey,
    payer: &Keypair,
    blockhash: Hash,
    seq: u64,
    amount: u64,
    next_key: &[u8; WOTS_KEY_LEN],
    signature: &[u8; WOTS_SIG_LEN],
) -> Result<(VersionedTransaction, usize), Error> {
    let ix = Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new(*vault, false),
            AccountMeta::new(*destination, false),
        ],
        data: program::encode_withdraw_pq(seq, amount, next_key, signature),
    };
    finish(
        &[compute_budget_ix(COMPUTE_UNIT_LIMIT), ix],
        payer,
        blockhash,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn lockdown_tx(
    program_id: &Pubkey,
    vault: &Pubkey,
    payer: &Keypair,
    blockhash: Hash,
    seq: u64,
    next_key: &[u8; WOTS_KEY_LEN],
    signature: &[u8; WOTS_SIG_LEN],
) -> Result<(VersionedTransaction, usize), Error> {
    let ix = Instruction {
        program_id: *program_id,
        accounts: vec![AccountMeta::new(*vault, false)],
        data: program::encode_lockdown(seq, next_key, signature),
    };
    finish(
        &[compute_budget_ix(COMPUTE_UNIT_LIMIT), ix],
        payer,
        blockhash,
        None,
    )
}

/// `withdraw_ed25519`. The owner signs, and the funds must go to the owner.
#[allow(clippy::too_many_arguments)]
pub fn withdraw_ed25519_tx(
    program_id: &Pubkey,
    vault: &Pubkey,
    feed: &Pubkey,
    owner: &Keypair,
    payer: &Keypair,
    blockhash: Hash,
    amount: u64,
) -> Result<(VersionedTransaction, usize), Error> {
    let ix = Instruction {
        program_id: *program_id,
        accounts: vec![
            AccountMeta::new_readonly(owner.pubkey(), true),
            AccountMeta::new(*vault, false),
            AccountMeta::new_readonly(*feed, false),
            AccountMeta::new(owner.pubkey(), false),
        ],
        data: program::encode_withdraw_ed25519(amount),
    };
    // `finish` drops the duplicate when the owner is also the fee payer.
    finish(&[ix], payer, blockhash, Some(owner))
}

/// Read a vault, confirming the account belongs to the program.
pub async fn read_vault(
    rpc: &rpc::Rpc,
    program_id: &Pubkey,
    vault: &Pubkey,
) -> Result<program::Vault, Error> {
    let address = vault.to_string();
    let account = rpc.account(&address).await?;
    let expected = program_id.to_string();
    if account.owner != expected {
        return Err(Error::WrongOwner {
            address,
            owner: account.owner,
            expected,
        });
    }
    Ok(program::Vault::decode(&account.data)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payer() -> Keypair {
        Keypair::new()
    }

    #[test]
    fn k1_the_relayer_key_can_come_from_an_env_var_or_a_file() {
        // A hosted publisher gets secrets as environment variables. Both paths
        // must produce the same signer, or the fee payer silently differs
        // between the laptop and the host and every transaction fails for a
        // reason the error does not name.
        let original = Keypair::new();
        let json = serde_json::to_string(&original.to_bytes().to_vec()).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relayer.json");
        std::fs::write(&path, &json).unwrap();

        let from_file = load_keypair(path.to_str().unwrap()).unwrap();
        let from_env = parse_keypair(&json, "RELAYER_KEYPAIR_JSON").unwrap();
        assert_eq!(from_file.pubkey(), original.pubkey());
        assert_eq!(from_env.pubkey(), original.pubkey());
    }

    #[test]
    fn k2_a_malformed_key_names_its_source_and_never_its_contents() {
        // The error is logged and may reach an operator's terminal or a host's
        // log stream. Echoing the value there would publish the secret to
        // wherever those go.
        let secret = "[1,2,3,\"NOTAKEYBUTSECRET\"]";
        let err = parse_keypair(secret, "RELAYER_KEYPAIR_JSON").unwrap_err();
        let shown = err.to_string();
        assert!(shown.contains("RELAYER_KEYPAIR_JSON"), "{shown}");
        assert!(!shown.contains("NOTAKEYBUTSECRET"), "leaked: {shown}");

        // Right shape, wrong length: 32 bytes is a public key, not a keypair.
        let short = serde_json::to_string(&vec![7u8; 32]).unwrap();
        assert!(parse_keypair(&short, "x").is_err());
    }

    #[test]
    fn h1_update_price_fits_the_packet_with_room_to_spare() {
        let program_id = parse_pubkey("D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD").unwrap();
        let feed = Pubkey::new_unique();
        let (_, size) = update_price_tx(
            &program_id,
            &feed,
            &payer(),
            Hash::default(),
            7,
            132_218_473,
            -6,
            4_367_414,
            1_765_238_400,
            1_765_238_430,
            &[0xAB; WOTS_KEY_LEN],
            &[0xCD; WOTS_SIG_LEN],
        )
        .unwrap();
        // docs/measurements.md records 1,185 bytes. Hold the number here so a
        // change to the account list or the arguments is visible immediately.
        assert_eq!(size, 1185, "transaction size changed; re-check the budget");
        assert!(
            MAX_TX_BYTES - size == 47,
            "47 bytes of slack, one account's worth is 33"
        );
    }

    #[test]
    fn h5_a_rebroadcast_changes_the_blockhash_and_nothing_signed() {
        // The stuck-pending case from `docs/threat-model.md`: when a
        // transaction never confirms, the publisher retries the *stored*
        // payload with a fresh blockhash forever rather than signing again,
        // because two signatures at one Winternitz position let anyone forge a
        // third. That makes this the property the whole retry design rests on,
        // so it is pinned here: the instruction data must be byte-identical
        // across retries, and only the blockhash may differ.
        let program_id = parse_pubkey("D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD").unwrap();
        let feed = Pubkey::new_unique();
        let payer = payer();
        let next_key = [0xAB; WOTS_KEY_LEN];
        let signature = [0xCD; WOTS_SIG_LEN];
        let build = |blockhash| {
            update_price_tx(
                &program_id,
                &feed,
                &payer,
                blockhash,
                7,
                132_218_473,
                -6,
                4_367_414,
                1_765_238_400,
                1_765_238_430,
                &next_key,
                &signature,
            )
            .unwrap()
            .0
        };

        let first = build(Hash::default());
        let again = build(Hash::new_from_array([0x5A; 32]));

        let ix_of = |tx: &VersionedTransaction| tx.message.instructions().to_vec();
        assert_eq!(
            ix_of(&first),
            ix_of(&again),
            "a retry re-derived the instruction data; nothing signed may change between retries"
        );
        assert_ne!(
            first.message.recent_blockhash(),
            again.message.recent_blockhash(),
            "a retry must carry a fresh blockhash or it expires the same way"
        );

        // And the signature that goes out is the stored one, not a fresh one.
        let data = &ix_of(&first)
            .iter()
            .max_by_key(|ix| ix.data.len())
            .expect("an instruction")
            .data
            .clone();
        assert!(
            data.windows(WOTS_SIG_LEN).any(|w| w == signature),
            "the stored Winternitz signature is not the one being broadcast"
        );
    }

    #[test]
    fn h2_init_feed_fits_too() {
        let program_id = parse_pubkey("D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD").unwrap();
        let feed = Pubkey::new_unique();
        let (_, size) = init_feed_tx(
            &program_id,
            &feed,
            &payer(),
            Hash::default(),
            &[1u8; 32],
            &[2u8; 32],
            &[3u8; WOTS_KEY_LEN],
        )
        .unwrap();
        assert!(size < MAX_TX_BYTES, "init_feed was {size} bytes");
    }

    #[test]
    fn h3_feed_address_depends_on_the_first_key() {
        // The front-running defence: change key0 and the address changes, so a
        // front-runner creates a different, unused account.
        let program_id = parse_pubkey("D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD").unwrap();
        let (a, _) = feed_address(&program_id, &[1; 32], &[2; 32], &[3; WOTS_KEY_LEN]);
        let (b, _) = feed_address(&program_id, &[1; 32], &[2; 32], &[4; WOTS_KEY_LEN]);
        assert_ne!(a, b);
        // Deterministic, so init-feeds and the publisher agree without a registry.
        let (again, _) = feed_address(&program_id, &[1; 32], &[2; 32], &[3; WOTS_KEY_LEN]);
        assert_eq!(a, again);
    }

    #[test]
    fn h4_a_malformed_keypair_file_is_named_not_panicked_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.json");
        std::fs::write(&path, b"[1,2,3]").unwrap();
        let err = load_keypair(path.to_str().unwrap()).unwrap_err();
        assert!(matches!(err, Error::MalformedKeypair { .. }), "{err}");

        let missing = load_keypair("/nonexistent/keys/relayer.json").unwrap_err();
        assert!(matches!(missing, Error::ReadKeypair { .. }), "{missing}");
    }
}
