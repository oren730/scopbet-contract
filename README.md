# SCOPBET Casino — Smart Contract

Solana on-chain program for the SCOPBET decentralized casino. Players wager SOL, SCOP, or USDC into separate pots. A deterministic winner is selected when the countdown ends.

**Program ID:** `FvVw5ouo94a1VBKLDepJyeahA54UmWzqThHC4cEjZ3US`

**Network:** Solana Testnet

## How It Works

1. **Deposit** — Players call `depositSol` or `depositSpl` to wager into one of three pots (SOL, SCOP, USDC)
2. **Winner Selection** — `selectWinner` reads all 3 pot accounts, builds a combined SHA-256 hash seed from round data + fixed prices, and picks ONE winner across all pots
3. **Claim** — The winner calls `claimSol` / `claimSpl` to collect each pot. The on-chain `winner` field must match.

## Provably Fair Winner Selection

The winner is selected **deterministically** using SHA-256:

```
seed = SHA-256(
  round_id (from each pot) +
  participant addresses + amounts + token types (all 3 pots) +
  fixed_sol_price_cents (13500) +
  fixed_scop_price_micro_cents (300)
)

winner_index = seed_as_u64 % total_weighted_entries
```

**Key properties:**
- **Deterministic**: Same inputs always produce the same winner. Any client can verify.
- **Fixed prices**: Winner selection uses hardcoded prices (`SOL = $135.00`, `SCOP = $0.000003`), not live market prices. This ensures all clients compute the same result.
- **Weighted by USD value**: Each player's chance of winning is proportional to the USD value of their wager (with optional SCOP boost applied).
- **No house edge**: 100% of each pot goes to the winner. (Rake may be added in a future version.)

## SCOP Boost System

- **Wager Boost**: +20% winning power when wagering with SCOP
- **Hold Boost** (stacks, applies to ALL token wagers):
  - SILVER: Hold 100K+ SCOP → +5%
  - GOLD: Hold 1M+ SCOP → +10%
  - DIAMOND: Hold 10M+ SCOP → +15%
- **Max combo**: +35% (wager with SCOP + Diamond hold tier)

Boosts increase winning power (chance to win), not the prize amount.

## Instructions

| Instruction | Description |
|---|---|
| `initializePot` | Create a new pot PDA for a token type |
| `depositSol` | Wager SOL into the SOL pot |
| `depositSpl` | Wager SCOP or USDC into their respective pots |
| `selectWinner` | Deterministically pick the round winner across all 3 pots |
| `claimSol` | Winner claims the SOL pot |
| `claimSpl` | Winner claims a SPL pot (SCOP or USDC) |
| `withdrawSol` | Withdraw SOL wager before round starts |
| `withdrawSpl` | Withdraw SPL wager before round starts |

## PDA Seeds

Pot accounts are derived with: `[b"pot", &[token_type]]`
- `token_type = 0` → SOL pot
- `token_type = 1` → SCOP pot
- `token_type = 2` → USDC pot

## Token Addresses (Testnet)

- SCOP: `2QoHnvgGaMSZ66N7gRXJdrShnQQWHBSCyNHvr3rWgh2b` (6 decimals)
- USDC: `9w2rLJdkGgfEkunfXrmy21mbW2ADkKWCWrk9pW8kGuTK` (6 decimals)

## Verify the Build

```bash
anchor verify FvVw5ouo94a1VBKLDepJyeahA54UmWzqThHC4cEjZ3US --provider.cluster testnet
```

This confirms the deployed bytecode matches this source code.

## Build Locally

```bash
anchor build
```

## License

MIT
