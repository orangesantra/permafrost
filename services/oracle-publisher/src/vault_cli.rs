//! The `vault` subcommands.
//!
//! This is the reference client for the vault: the frontend will do the same
//! things through `@solana/web3.js`, so the shapes here are what it should
//! mirror. Every signed message is built through `pq-core`, never re-encoded.

use anyhow::{bail, Context as _};
use pq_core::{usd_e6_for_lamports, VaultActionKind, WOTS_KEY_LEN};
use solana_pubkey::Pubkey;
use solana_signer::Signer as _;

use crate::{chain, program::VaultMode, publish::Context, rpc};

const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

/// The vault's KDF domain. One vault per publisher seed for now; a second
/// would need its own label here, the same way feeds are separated.
pub fn vault_domain(label: &str) -> [u8; 32] {
    pq_core::feed_id_from_label(label)
}

fn sol(lamports: u64) -> String {
    format!("{:.9} SOL", lamports as f64 / LAMPORTS_PER_SOL as f64)
}

fn usd(usd_e6: u64) -> String {
    format!("${}.{:06}", usd_e6 / 1_000_000, usd_e6 % 1_000_000)
}

/// Derive this vault's address from the publisher's own key and the policy.
pub fn address(
    ctx: &Context,
    label: &str,
    feed: &Pubkey,
    owner: &Pubkey,
    daily_limit_usd_e6: u64,
) -> anyhow::Result<(Pubkey, [u8; WOTS_KEY_LEN])> {
    let domain = vault_domain(label);
    let key0 = ctx.signer.verifying_key_at(&domain, 0)?;
    let (addr, _) = chain::vault_address(&ctx.program_id, &key0, owner, feed, daily_limit_usd_e6);
    Ok((addr, key0))
}

async fn blockhash(ctx: &Context) -> anyhow::Result<solana_hash::Hash> {
    let (hash, _) = ctx.rpc.latest_blockhash().await?;
    Ok(hash.parse().unwrap_or_default())
}

async fn confirm(ctx: &Context, signature: &str) -> anyhow::Result<()> {
    for _ in 0..30 {
        if let rpc::Confirmation::Landed { status, err } = ctx.rpc.confirmation(signature).await? {
            if let Some(e) = err {
                bail!("transaction {signature} landed but failed: {e}");
            }
            if status == "confirmed" || status == "finalized" {
                return Ok(());
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    }
    bail!("transaction {signature} was not confirmed in time")
}

/// Print a vault's state, including what the hot key may still spend today.
pub async fn show(ctx: &Context, vault: &Pubkey) -> anyhow::Result<()> {
    let v = chain::read_vault(&ctx.rpc, &ctx.program_id, vault).await?;
    let lamports = ctx.rpc.account(&vault.to_string()).await?.lamports;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;

    println!("vault              {vault}");
    println!("mode               {:?}", v.mode);
    println!("seq                {}", v.seq);
    println!("current_key        {}…", hex6(&v.current_key));
    println!(
        "owner_ed25519      {}",
        Pubkey::new_from_array(v.owner_ed25519)
    );
    println!("feed               {}", Pubkey::new_from_array(v.feed));
    println!("daily limit        {}", usd(v.daily_limit_usd_e6));
    println!("spent today        {}", usd(v.spent_usd_e6));
    println!("remaining today    {}", usd(v.remaining_usd_e6(now)));
    println!("balance            {}", sol(lamports));
    if v.mode == VaultMode::PqOnly {
        println!("\nThe Ed25519 path is permanently disabled on this vault.");
    }
    Ok(())
}

pub async fn open(
    ctx: &Context,
    label: &str,
    feed: &Pubkey,
    owner: &Pubkey,
    daily_limit_usd_e6: u64,
) -> anyhow::Result<Pubkey> {
    let (vault, key0) = address(ctx, label, feed, owner, daily_limit_usd_e6)?;
    if chain::read_vault(&ctx.rpc, &ctx.program_id, &vault)
        .await
        .is_ok()
    {
        println!("vault already exists at {vault}");
        return Ok(vault);
    }
    let (tx, bytes) = chain::open_vault_tx(
        &ctx.program_id,
        &vault,
        feed,
        &ctx.payer,
        blockhash(ctx).await?,
        &key0,
        owner,
        daily_limit_usd_e6,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
    confirm(ctx, &signature).await?;
    println!("opened {vault} ({bytes} B) tx {signature}");
    println!("  key0 {}…  limit {}", hex6(&key0), usd(daily_limit_usd_e6));
    Ok(vault)
}

pub async fn deposit(ctx: &Context, vault: &Pubkey, lamports: u64) -> anyhow::Result<()> {
    let (tx, bytes) = chain::deposit_tx(
        &ctx.program_id,
        vault,
        &ctx.payer,
        blockhash(ctx).await?,
        lamports,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
    confirm(ctx, &signature).await?;
    println!("deposited {} ({bytes} B) tx {signature}", sol(lamports));
    Ok(())
}

pub async fn withdraw_pq(
    ctx: &Context,
    label: &str,
    vault: &Pubkey,
    destination: &Pubkey,
    lamports: u64,
) -> anyhow::Result<()> {
    let domain = vault_domain(label);
    let v = chain::read_vault(&ctx.rpc, &ctx.program_id, vault).await?;

    // T6: the key derived for this position must be the one the vault holds.
    let signed = ctx.signer.sign_vault_action(
        &ctx.program_id.to_bytes(),
        &vault.to_bytes(),
        &domain,
        v.seq,
        VaultActionKind::WithdrawSol,
        lamports,
        &destination.to_bytes(),
        &v.current_key,
    )?;

    let (tx, bytes) = chain::withdraw_pq_tx(
        &ctx.program_id,
        vault,
        destination,
        &ctx.payer,
        blockhash(ctx).await?,
        v.seq,
        lamports,
        &signed.next_key,
        &signed.wots_signature,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
    confirm(ctx, &signature).await?;
    println!(
        "withdrew {} to {destination} at seq {} ({bytes} B, salt trial {}) tx {signature}",
        sol(lamports),
        v.seq,
        signed.salt_trial
    );
    println!("  key rotated to {}…", hex6(&signed.next_key));
    Ok(())
}

pub async fn lockdown(ctx: &Context, label: &str, vault: &Pubkey) -> anyhow::Result<()> {
    let domain = vault_domain(label);
    let v = chain::read_vault(&ctx.rpc, &ctx.program_id, vault).await?;
    if v.mode == VaultMode::PqOnly {
        println!("already PqOnly; nothing to do");
        return Ok(());
    }
    let signed = ctx.signer.sign_vault_action(
        &ctx.program_id.to_bytes(),
        &vault.to_bytes(),
        &domain,
        v.seq,
        VaultActionKind::Lockdown,
        0,
        &[0u8; 32],
        &v.current_key,
    )?;
    let (tx, bytes) = chain::lockdown_tx(
        &ctx.program_id,
        vault,
        &ctx.payer,
        blockhash(ctx).await?,
        v.seq,
        &signed.next_key,
        &signed.wots_signature,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
    confirm(ctx, &signature).await?;
    println!("locked down at seq {} ({bytes} B) tx {signature}", v.seq);
    println!("  the Ed25519 path is now permanently disabled");
    Ok(())
}

pub async fn withdraw_ed25519(
    ctx: &Context,
    vault: &Pubkey,
    owner_keypair_path: &str,
    lamports: u64,
) -> anyhow::Result<()> {
    let owner = chain::load_keypair(owner_keypair_path)?;
    let v = chain::read_vault(&ctx.rpc, &ctx.program_id, vault).await?;
    let feed = Pubkey::new_from_array(v.feed);

    // Report what the cap will be charged before sending, using the same
    // arithmetic the program runs, so a refusal is predictable rather than a
    // surprise error.
    let on_chain_feed = chain::read_feed(&ctx.rpc, &ctx.program_id, &feed).await?;
    let cost = usd_e6_for_lamports(lamports, on_chain_feed.price, on_chain_feed.expo)
        .context("valuing the withdrawal")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    println!(
        "{} at {}e{} costs {} of {} remaining today",
        sol(lamports),
        on_chain_feed.price,
        on_chain_feed.expo,
        usd(cost),
        usd(v.remaining_usd_e6(now))
    );

    let (tx, bytes) = chain::withdraw_ed25519_tx(
        &ctx.program_id,
        vault,
        &feed,
        &owner,
        &ctx.payer,
        blockhash(ctx).await?,
        lamports,
    )?;
    let signature = ctx.rpc.send_transaction(&chain::serialize(&tx)).await?;
    confirm(ctx, &signature).await?;
    println!(
        "withdrew {} to {} ({bytes} B) tx {signature}",
        sol(lamports),
        owner.pubkey()
    );
    Ok(())
}

fn hex6(bytes: &[u8]) -> String {
    bytes[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// Parse a SOL amount like `0.25` into lamports, without going through f64 for
/// the fractional part.
pub fn parse_sol(s: &str) -> anyhow::Result<u64> {
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let whole: u64 = whole.parse().context("whole part of the SOL amount")?;
    let mut frac_digits = frac.to_string();
    if frac_digits.len() > 9 {
        bail!("SOL amounts have at most 9 decimal places");
    }
    while frac_digits.len() < 9 {
        frac_digits.push('0');
    }
    let frac: u64 = if frac_digits.is_empty() {
        0
    } else {
        frac_digits.parse().context("fraction of the SOL amount")?
    };
    whole
        .checked_mul(LAMPORTS_PER_SOL)
        .and_then(|l| l.checked_add(frac))
        .context("SOL amount overflows u64 lamports")
}

/// Parse a USD amount like `100` or `99.50` into USD x 1e6.
pub fn parse_usd(s: &str) -> anyhow::Result<u64> {
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let whole: u64 = whole.parse().context("whole part of the USD amount")?;
    let mut frac_digits = frac.to_string();
    if frac_digits.len() > 6 {
        bail!("USD amounts have at most 6 decimal places");
    }
    while frac_digits.len() < 6 {
        frac_digits.push('0');
    }
    let frac: u64 = frac_digits.parse().context("fraction of the USD amount")?;
    whole
        .checked_mul(1_000_000)
        .and_then(|u| u.checked_add(frac))
        .context("USD amount overflows u64")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x1_sol_amounts_parse_exactly() {
        assert_eq!(parse_sol("1").unwrap(), 1_000_000_000);
        assert_eq!(parse_sol("0.25").unwrap(), 250_000_000);
        assert_eq!(parse_sol("0.000000001").unwrap(), 1);
        // 0.1 is not representable in binary floating point; parsing the
        // fraction as an integer keeps it exact.
        assert_eq!(parse_sol("0.1").unwrap(), 100_000_000);
        // 9 decimals is exactly lamport precision, so this is valid.
        assert_eq!(parse_sol("12.345678901").unwrap(), 12_345_678_901);
        // A tenth decimal place cannot be represented and is refused rather
        // than silently truncated.
        assert!(parse_sol("1.0000000001").is_err());
        assert!(parse_sol("abc").is_err());
    }

    #[test]
    fn x2_usd_amounts_parse_exactly() {
        assert_eq!(parse_usd("100").unwrap(), 100_000_000);
        assert_eq!(parse_usd("99.5").unwrap(), 99_500_000);
        assert_eq!(parse_usd("0.000001").unwrap(), 1);
        assert!(parse_usd("1.0000001").is_err());
    }

    #[test]
    fn x3_vault_domains_are_separated_by_label() {
        assert_ne!(vault_domain("main"), vault_domain("backup"));
        assert_eq!(vault_domain("main"), vault_domain("main"));
        // And separated from feed ids only by the label, which is why a vault
        // label must never collide with a feed label.
        assert_eq!(
            vault_domain("SOL/USD"),
            pq_core::feed_id_from_label("SOL/USD")
        );
    }
}
