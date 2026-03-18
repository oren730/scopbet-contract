use anchor_lang::prelude::*;
use anchor_lang::solana_program::{system_instruction, program::invoke, hash::hash, sysvar::rent::Rent};
use anchor_spl::token::{self, Token, TokenAccount, Mint, Transfer};
use anchor_spl::associated_token::AssociatedToken;

declare_id!("FvVw5ouo94a1VBKLDepJyeahA54UmWzqThHC4cEjZ3US");

#[program]
pub mod pot_casino {
    use super::*;

    pub fn initialize_pot(ctx: Context<InitializePot>, token_type: u8) -> Result<()> {
        require!(token_type <= 2, PotError::InvalidTokenType);
        msg!("SCOPBET_LOG: Version 3.0.0 - Initialized pot for token_type={}", token_type);
        let pot = &mut ctx.accounts.pot;
        pot.token_type = token_type;
        pot.round_id = 1;
        pot.total_amount = 0;
        pot.start_time = 0;
        pot.end_time = 0;
        pot.bump = ctx.bumps.pot;
        pot.winner = Pubkey::default();
        pot.participants = Vec::new();
        Ok(())
    }

    pub fn deposit_sol(ctx: Context<DepositSol>, amount: u64) -> Result<()> {
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == 0, PotError::WrongTokenType);
        // Block deposits if winner already selected (pending claim)
        require!(pot.winner == Pubkey::default(), PotError::RoundPendingClaim);
        let clock = Clock::get()?;

        let transfer_ix = system_instruction::transfer(
            &ctx.accounts.user.key(),
            &pot.key(),
            amount,
        );
        invoke(
            &transfer_ix,
            &[
                ctx.accounts.user.to_account_info(),
                pot.to_account_info(),
                ctx.accounts.system_program.to_account_info(),
            ],
        )?;

        let player_pubkey = ctx.accounts.user.key();
        if let Some(participant) = pot.participants.iter_mut().find(|p| p.address == player_pubkey) {
            participant.amount += amount;
        } else {
            if pot.participants.len() < 20 {
                pot.participants.push(OnChainParticipant {
                    address: player_pubkey,
                    amount,
                    token_type: 0,
                });
            }
        }

        pot.total_amount += amount;

        if pot.participants.len() >= 2 && pot.end_time == 0 {
            pot.start_time = clock.unix_timestamp;
            pot.end_time = clock.unix_timestamp + 60;
            msg!("SCOPBET_LOG: Timer Started! Target: {}", pot.end_time);
        }

        Ok(())
    }

    pub fn deposit_spl(ctx: Context<DepositSpl>, amount: u64, token_type: u8) -> Result<()> {
        require!(token_type == 1 || token_type == 2, PotError::InvalidTokenType);
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == token_type, PotError::WrongTokenType);
        // Block deposits if winner already selected (pending claim)
        require!(pot.winner == Pubkey::default(), PotError::RoundPendingClaim);
        let clock = Clock::get()?;

        let cpi_accounts = Transfer {
            from: ctx.accounts.user_token_account.to_account_info(),
            to: ctx.accounts.pot_token_account.to_account_info(),
            authority: ctx.accounts.user.to_account_info(),
        };
        let cpi_ctx = CpiContext::new(ctx.accounts.token_program.to_account_info(), cpi_accounts);
        token::transfer(cpi_ctx, amount)?;

        let player_pubkey = ctx.accounts.user.key();
        if let Some(participant) = pot.participants.iter_mut().find(|p| p.address == player_pubkey) {
            participant.amount += amount;
        } else {
            if pot.participants.len() < 20 {
                pot.participants.push(OnChainParticipant {
                    address: player_pubkey,
                    amount,
                    token_type,
                });
            }
        }

        pot.total_amount += amount;

        if pot.participants.len() >= 2 && pot.end_time == 0 {
            pot.start_time = clock.unix_timestamp;
            pot.end_time = clock.unix_timestamp + 60;
            msg!("SCOPBET_LOG: Timer Started! Target: {}", pot.end_time);
        }

        Ok(())
    }

    pub fn withdraw_sol(ctx: Context<WithdrawSol>) -> Result<()> {
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == 0, PotError::WrongTokenType);
        require!(pot.end_time == 0, PotError::RoundAlreadyStarted);

        let user_key = ctx.accounts.user.key();
        let participant = pot.participants.iter().find(|p| p.address == user_key);
        require!(participant.is_some(), PotError::NotAParticipant);
        let withdraw_amount = participant.unwrap().amount;

        **pot.to_account_info().try_borrow_mut_lamports()? -= withdraw_amount;
        **ctx.accounts.user.try_borrow_mut_lamports()? += withdraw_amount;

        pot.total_amount -= withdraw_amount;
        pot.participants.retain(|p| p.address != user_key);

        msg!("SCOPBET_LOG: SOL Withdrawal: {} withdrew {}", user_key, withdraw_amount);
        Ok(())
    }

    pub fn withdraw_spl(ctx: Context<WithdrawSpl>, token_type: u8) -> Result<()> {
        require!(token_type == 1 || token_type == 2, PotError::InvalidTokenType);
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == token_type, PotError::WrongTokenType);
        require!(pot.end_time == 0, PotError::RoundAlreadyStarted);

        let user_key = ctx.accounts.user.key();
        let participant = pot.participants.iter().find(|p| p.address == user_key);
        require!(participant.is_some(), PotError::NotAParticipant);
        let withdraw_amount = participant.unwrap().amount;

        let pot_bump = pot.bump;
        let tt = [token_type];
        let signer_seeds: &[&[&[u8]]] = &[&[b"pot", &tt, &[pot_bump]]];

        let cpi_accounts = Transfer {
            from: ctx.accounts.pot_token_account.to_account_info(),
            to: ctx.accounts.user_token_account.to_account_info(),
            authority: pot.to_account_info(),
        };
        let cpi_ctx = CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );
        token::transfer(cpi_ctx, withdraw_amount)?;

        pot.total_amount -= withdraw_amount;
        pot.participants.retain(|p| p.address != user_key);

        msg!("SCOPBET_LOG: SPL Withdrawal: {} withdrew {} (token_type={})", user_key, withdraw_amount, token_type);
        Ok(())
    }

    /// Unified winner selection across all 3 pots.
    /// Reads all pot accounts, builds a combined hash seed, picks ONE winner.
    /// Stores winner pubkey in each active pot for subsequent claim instructions.
    pub fn select_winner(ctx: Context<SelectWinner>, sol_price_cents: u64, scop_price_micro_cents: u64) -> Result<()> {
        let sol_pot = &ctx.accounts.sol_pot;
        let scop_pot = &ctx.accounts.scop_pot;
        let usdc_pot = &ctx.accounts.usdc_pot;

        // At least one pot must have participants
        let has_participants = !sol_pot.participants.is_empty()
            || !scop_pot.participants.is_empty()
            || !usdc_pot.participants.is_empty();
        require!(has_participants, PotError::NoPotActive);

        // Use the highest round_id as the canonical round
        let round_id = sol_pot.round_id.max(scop_pot.round_id).max(usdc_pot.round_id);

        // Build unified hash seed: round_id + all 3 pots' data in fixed order
        let mut seed_data: Vec<u8> = Vec::new();
        seed_data.extend_from_slice(&round_id.to_le_bytes());
        for pot in [sol_pot, scop_pot, usdc_pot] {
            seed_data.extend_from_slice(&pot.total_amount.to_le_bytes());
            for p in pot.participants.iter() {
                seed_data.extend_from_slice(p.address.as_ref());
                seed_data.extend_from_slice(&p.amount.to_le_bytes());
            }
        }
        // Include prices in hash so all callers must use same prices for same result
        seed_data.extend_from_slice(&sol_price_cents.to_le_bytes());
        seed_data.extend_from_slice(&scop_price_micro_cents.to_le_bytes());

        let hash_result = hash(&seed_data);
        let mut seed = [0u8; 8];
        seed.copy_from_slice(&hash_result.to_bytes()[..8]);
        let random_num = u64::from_le_bytes(seed);

        // Build unified weight map: normalize all amounts to micro-USD-cents
        // SOL: (lamports * sol_price_cents) / 1_000_000_000  → cents
        // SCOP: (micro_scop * scop_price_micro_cents) / 1_000_000_000_000  → cents
        // USDC: micro_usdc / 100  → cents (1 USDC = 1_000_000 micro, / 100 = 10_000 cents)
        let mut weight_map: Vec<(Pubkey, u128)> = Vec::new();
        for pot in [sol_pot, scop_pot, usdc_pot] {
            for p in pot.participants.iter() {
                let weight: u128 = match pot.token_type {
                    0 => (p.amount as u128) * (sol_price_cents as u128) / 1_000_000_000,
                    1 => (p.amount as u128) * (scop_price_micro_cents as u128) / 1_000_000_000_000,
                    2 => (p.amount as u128) / 100,
                    _ => 0,
                };
                let weight = weight.max(1); // Minimum 1 weight unit
                if let Some(entry) = weight_map.iter_mut().find(|(addr, _)| *addr == p.address) {
                    entry.1 += weight;
                } else {
                    weight_map.push((p.address, weight));
                }
            }
        }

        let total_weight: u128 = weight_map.iter().map(|(_, w)| *w).sum();
        require!(total_weight > 0, PotError::NoPotActive);

        let winning_ticket = (random_num as u128) % total_weight;
        let mut cumulative: u128 = 0;
        let mut winner = weight_map[0].0;
        for (addr, weight) in weight_map.iter() {
            cumulative += weight;
            if winning_ticket < cumulative {
                winner = *addr;
                break;
            }
        }

        msg!("SCOPBET_LOG: Unified Winner Selected: {} (round={})", winner, round_id);

        // Store winner in all active pots
        let sol_pot = &mut ctx.accounts.sol_pot;
        if !sol_pot.participants.is_empty() {
            sol_pot.winner = winner;
        }
        let scop_pot = &mut ctx.accounts.scop_pot;
        if !scop_pot.participants.is_empty() {
            scop_pot.winner = winner;
        }
        let usdc_pot = &mut ctx.accounts.usdc_pot;
        if !usdc_pot.participants.is_empty() {
            usdc_pot.winner = winner;
        }

        Ok(())
    }

    /// Claim SOL pot — winner must match stored winner from select_winner
    pub fn claim_sol(ctx: Context<ClaimSol>) -> Result<()> {
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == 0, PotError::WrongTokenType);
        if pot.participants.is_empty() { return Ok(()); }
        require!(pot.winner != Pubkey::default(), PotError::WinnerNotSelected);
        require!(ctx.accounts.winner_account.key() == pot.winner, PotError::WrongWinner);

        msg!("SCOPBET_LOG: SOL Claim: {} receives {}", pot.winner, pot.total_amount);

        let amount_to_transfer = pot.total_amount;
        **pot.to_account_info().try_borrow_mut_lamports()? -= amount_to_transfer;
        **ctx.accounts.winner_account.try_borrow_mut_lamports()? += amount_to_transfer;

        pot.round_id += 1;
        pot.total_amount = 0;
        pot.start_time = 0;
        pot.end_time = 0;
        pot.winner = Pubkey::default();
        pot.participants.clear();

        Ok(())
    }

    /// Claim SPL pot (SCOP or USDC) — winner must match stored winner from select_winner
    pub fn claim_spl(ctx: Context<ClaimSpl>, token_type: u8) -> Result<()> {
        require!(token_type == 1 || token_type == 2, PotError::InvalidTokenType);
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == token_type, PotError::WrongTokenType);
        if pot.participants.is_empty() { return Ok(()); }
        require!(pot.winner != Pubkey::default(), PotError::WinnerNotSelected);
        require!(ctx.accounts.winner_account.key() == pot.winner, PotError::WrongWinner);

        msg!("SCOPBET_LOG: SPL Claim: {} receives {} (token_type={})", pot.winner, pot.total_amount, token_type);

        let amount_to_transfer = pot.total_amount;
        let pot_bump = pot.bump;
        let tt = [token_type];
        let signer_seeds: &[&[&[u8]]] = &[&[b"pot", &tt, &[pot_bump]]];

        let cpi_accounts = Transfer {
            from: ctx.accounts.pot_token_account.to_account_info(),
            to: ctx.accounts.winner_token_account.to_account_info(),
            authority: pot.to_account_info(),
        };
        let cpi_ctx = CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );
        token::transfer(cpi_ctx, amount_to_transfer)?;

        pot.round_id += 1;
        pot.total_amount = 0;
        pot.start_time = 0;
        pot.end_time = 0;
        pot.winner = Pubkey::default();
        pot.participants.clear();

        Ok(())
    }

    /// Migrate old pot accounts to new layout (adds 32-byte winner field)
    pub fn migrate_pot(ctx: Context<MigratePot>, token_type: u8) -> Result<()> {
        require!(token_type <= 2, PotError::InvalidTokenType);
        let pot_info = ctx.accounts.pot.to_account_info();
        let old_data = pot_info.data.borrow().to_vec();
        let old_len = old_data.len();
        let new_len = old_len + 32;

        // Realloc
        pot_info.realloc(new_len, false)?;
        // Transfer rent difference
        let rent = Rent::get()?;
        let new_rent = rent.minimum_balance(new_len);
        let old_rent = rent.minimum_balance(old_len);
        if new_rent > old_rent {
            let diff = new_rent - old_rent;
            let transfer_ix = system_instruction::transfer(
                &ctx.accounts.payer.key(),
                &pot_info.key(),
                diff,
            );
            invoke(
                &transfer_ix,
                &[
                    ctx.accounts.payer.to_account_info(),
                    pot_info.clone(),
                    ctx.accounts.system_program.to_account_info(),
                ],
            )?;
        }

        // Shift data: move everything from offset 42 right by 32 bytes to make room for winner
        let mut data = pot_info.data.borrow_mut();
        // Copy from end to avoid overlap issues
        let shift_start = 42;
        let shift_len = old_len - shift_start;
        for i in (0..shift_len).rev() {
            data[shift_start + 32 + i] = data[shift_start + i];
        }
        // Zero out the winner field (42..74)
        for i in 42..74 {
            data[i] = 0;
        }

        msg!("SCOPBET_LOG: Migrated pot token_type={} from {} to {} bytes", token_type, old_len, new_len);
        Ok(())
    }

    // Keep old instructions as aliases so existing frontend still works during transition
    pub fn resolve_winner_sol(ctx: Context<ResolveWinnerSol>) -> Result<()> {
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == 0, PotError::WrongTokenType);
        if pot.participants.is_empty() { return Ok(()); }
        require!(pot.winner != Pubkey::default(), PotError::WinnerNotSelected);
        require!(ctx.accounts.winner_account.key() == pot.winner, PotError::WrongWinner);

        let amount_to_transfer = pot.total_amount;
        **pot.to_account_info().try_borrow_mut_lamports()? -= amount_to_transfer;
        **ctx.accounts.winner_account.try_borrow_mut_lamports()? += amount_to_transfer;

        pot.round_id += 1;
        pot.total_amount = 0;
        pot.start_time = 0;
        pot.end_time = 0;
        pot.winner = Pubkey::default();
        pot.participants.clear();
        Ok(())
    }

    pub fn resolve_winner_spl(ctx: Context<ResolveWinnerSpl>, token_type: u8) -> Result<()> {
        require!(token_type == 1 || token_type == 2, PotError::InvalidTokenType);
        let pot = &mut ctx.accounts.pot;
        require!(pot.token_type == token_type, PotError::WrongTokenType);
        if pot.participants.is_empty() { return Ok(()); }
        require!(pot.winner != Pubkey::default(), PotError::WinnerNotSelected);
        require!(ctx.accounts.winner_account.key() == pot.winner, PotError::WrongWinner);

        let amount_to_transfer = pot.total_amount;
        let pot_bump = pot.bump;
        let tt = [token_type];
        let signer_seeds: &[&[&[u8]]] = &[&[b"pot", &tt, &[pot_bump]]];

        let cpi_accounts = Transfer {
            from: ctx.accounts.pot_token_account.to_account_info(),
            to: ctx.accounts.winner_token_account.to_account_info(),
            authority: pot.to_account_info(),
        };
        let cpi_ctx = CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            cpi_accounts,
            signer_seeds,
        );
        token::transfer(cpi_ctx, amount_to_transfer)?;

        pot.round_id += 1;
        pot.total_amount = 0;
        pot.start_time = 0;
        pot.end_time = 0;
        pot.winner = Pubkey::default();
        pot.participants.clear();
        Ok(())
    }
}

#[derive(Accounts)]
#[instruction(token_type: u8)]
pub struct InitializePot<'info> {
    #[account(
        init,
        payer = user,
        space = 8 + 1 + 8 + 8 + 8 + 8 + 1 + 32 + 4 + (32 + 8 + 1) * 20,
        seeds = [b"pot".as_ref(), &[token_type]],
        bump
    )]
    pub pot: Account<'info, Pot>,
    #[account(mut)]
    pub user: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct DepositSol<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    #[account(mut)]
    pub user: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct DepositSpl<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    pub mint: Account<'info, Mint>,
    #[account(
        mut,
        associated_token::mint = mint,
        associated_token::authority = user,
    )]
    pub user_token_account: Account<'info, TokenAccount>,
    #[account(
        init_if_needed,
        payer = user,
        associated_token::mint = mint,
        associated_token::authority = pot,
    )]
    pub pot_token_account: Account<'info, TokenAccount>,
    #[account(mut)]
    pub user: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct WithdrawSol<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    #[account(mut)]
    pub user: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct WithdrawSpl<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    pub mint: Account<'info, Mint>,
    #[account(
        mut,
        associated_token::mint = mint,
        associated_token::authority = user,
    )]
    pub user_token_account: Account<'info, TokenAccount>,
    #[account(
        mut,
        associated_token::mint = mint,
        associated_token::authority = pot,
    )]
    pub pot_token_account: Account<'info, TokenAccount>,
    #[account(mut)]
    pub user: Signer<'info>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct SelectWinner<'info> {
    #[account(mut, seeds = [b"pot", &[0u8]], bump = sol_pot.bump)]
    pub sol_pot: Account<'info, Pot>,
    #[account(mut, seeds = [b"pot", &[1u8]], bump = scop_pot.bump)]
    pub scop_pot: Account<'info, Pot>,
    #[account(mut, seeds = [b"pot", &[2u8]], bump = usdc_pot.bump)]
    pub usdc_pot: Account<'info, Pot>,
    #[account(mut)]
    pub caller: Signer<'info>,
}

#[derive(Accounts)]
pub struct ClaimSol<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    /// CHECK: Must match pot.winner
    #[account(mut)]
    pub winner_account: AccountInfo<'info>,
}

#[derive(Accounts)]
pub struct ClaimSpl<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    pub mint: Account<'info, Mint>,
    #[account(
        mut,
        associated_token::mint = mint,
        associated_token::authority = pot,
    )]
    pub pot_token_account: Account<'info, TokenAccount>,
    #[account(
        init_if_needed,
        payer = payer,
        associated_token::mint = mint,
        associated_token::authority = winner_account,
    )]
    pub winner_token_account: Account<'info, TokenAccount>,
    /// CHECK: Must match pot.winner
    #[account(mut)]
    pub winner_account: AccountInfo<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
#[instruction(token_type: u8)]
pub struct MigratePot<'info> {
    /// CHECK: We manually handle the data migration
    #[account(mut, seeds = [b"pot", &[token_type]], bump)]
    pub pot: AccountInfo<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub system_program: Program<'info, System>,
}

// Keep old account structs for backward compatibility
#[derive(Accounts)]
pub struct ResolveWinnerSol<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    /// CHECK: Must match pot.winner
    #[account(mut)]
    pub winner_account: AccountInfo<'info>,
}

#[derive(Accounts)]
pub struct ResolveWinnerSpl<'info> {
    #[account(mut, seeds = [b"pot".as_ref(), &[pot.token_type]], bump = pot.bump)]
    pub pot: Account<'info, Pot>,
    pub mint: Account<'info, Mint>,
    #[account(
        mut,
        associated_token::mint = mint,
        associated_token::authority = pot,
    )]
    pub pot_token_account: Account<'info, TokenAccount>,
    #[account(
        init_if_needed,
        payer = payer,
        associated_token::mint = mint,
        associated_token::authority = winner_account,
    )]
    pub winner_token_account: Account<'info, TokenAccount>,
    /// CHECK: Must match pot.winner
    #[account(mut)]
    pub winner_account: AccountInfo<'info>,
    #[account(mut)]
    pub payer: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Default, Copy)]
pub struct OnChainParticipant {
    pub address: Pubkey,
    pub amount: u64,
    pub token_type: u8,
}

#[account]
pub struct Pot {
    pub token_type: u8,
    pub round_id: u64,
    pub total_amount: u64,
    pub start_time: i64,
    pub end_time: i64,
    pub bump: u8,
    pub winner: Pubkey,
    pub participants: Vec<OnChainParticipant>,
}

#[error_code]
pub enum PotError {
    #[msg("Invalid token type. Must be 0 (SOL), 1 (SCOP), or 2 (USDC).")]
    InvalidTokenType,
    #[msg("Wrong token type for this pot.")]
    WrongTokenType,
    #[msg("Round already started. Cannot withdraw.")]
    RoundAlreadyStarted,
    #[msg("You are not a participant in this pot.")]
    NotAParticipant,
    #[msg("Wrong winner account. Winner is determined deterministically.")]
    WrongWinner,
    #[msg("Winner has not been selected yet. Call select_winner first.")]
    WinnerNotSelected,
    #[msg("No pot has active participants.")]
    NoPotActive,
    #[msg("Round is pending claim. Cannot deposit until winner claims.")]
    RoundPendingClaim,
}
