//! Add lamports to a vault.

use anchor_lang::{prelude::*, system_program};

use crate::{error::PermafrostError, events::Deposited, state::Vault};

#[derive(Accounts)]
pub struct Deposit<'info> {
    #[account(mut)]
    pub depositor: Signer<'info>,
    #[account(mut)]
    pub vault: Account<'info, Vault>,
    pub system_program: Program<'info, System>,
}

pub fn handle_deposit(ctx: Context<Deposit>, amount: u64) -> Result<()> {
    require!(amount > 0, PermafrostError::ZeroAmount);

    // A CPI is needed here, unlike the withdrawals: the lamports are leaving an
    // account the System Program owns, not one this program owns.
    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.key(),
            system_program::Transfer {
                from: ctx.accounts.depositor.to_account_info(),
                to: ctx.accounts.vault.to_account_info(),
            },
        ),
        amount,
    )?;

    emit!(Deposited {
        vault: ctx.accounts.vault.key(),
        from: ctx.accounts.depositor.key(),
        amount,
    });
    Ok(())
}
