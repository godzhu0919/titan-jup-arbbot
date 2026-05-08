use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose, Engine as _};
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;

use crate::jupiter::swap_instructions::{AccountMeta, Instruction};

pub const TITAN_ROUTER_PROGRAM_ID: &str = "T1TANpTeScyeqVzzgNViGDNrkQ6qHz9KrSBS4aNXvGT";
pub const TITAN_ROUTER_STATE_ACCOUNT: &str = "D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM";
pub const BISONFI_PROGRAM_ID: &str = "BiSoNHVpsVZW2F7rx2eQ59yQwKxzU5NvBcmKshCSUypi";
pub const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const INSTRUCTIONS_SYSVAR_ID: &str = "Sysvar1nstructions1111111111111111111111111";
pub const ASSOCIATED_TOKEN_PROGRAM_ID: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const SYSTEM_PROGRAM_ID: &str = "11111111111111111111111111111111";

const SWAP_ROUTE_V2_DISCRIMINATOR: [u8; 8] = [249, 91, 84, 33, 69, 22, 0, 135];
const CAPTURED_USDC_SOURCE_TOKEN_ACCOUNT: &str = "3nnVbsCfN1mwUk2XSLCnjzY3bDDTdzpnKjvRmd8nESS2";
const CAPTURED_WSOL_DESTINATION_TOKEN_ACCOUNT: &str =
    "EW9diL91VgHY5i9qYScz53W3PihQPSnPoMtAKCo1Bs7J";
const CAPTURED_CBTC_DESTINATION_TOKEN_ACCOUNT: &str =
    "DxzCd13UK9S5ypM7zuqJPj5JMTKUNLbSfsa8Lbxtc8y8";

#[derive(Debug, Clone)]
pub struct TitanAccountConfig {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

impl TitanAccountConfig {
    pub fn readonly(pubkey: impl Into<String>) -> Self {
        Self {
            pubkey: pubkey.into(),
            is_signer: false,
            is_writable: false,
        }
    }

    pub fn writable(pubkey: impl Into<String>) -> Self {
        Self {
            pubkey: pubkey.into(),
            is_signer: false,
            is_writable: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TitanSwapParams {
    pub user_wallet: String,
    pub input_mint: String,
    pub output_mint: String,
    pub amount_in: u64,
    pub bisonfi_pool_accounts: Vec<TitanAccountConfig>,
    pub route_data_b64: Option<String>,
    pub raw_instruction_data_b64: Option<String>,
}

pub fn build_titan_swap_instruction(params: &TitanSwapParams) -> Result<Instruction> {
    if params.bisonfi_pool_accounts.is_empty() {
        bail!("Titan BisonFi pool accounts 未配置");
    }

    validate_pubkey(&params.user_wallet, "user_wallet")?;
    validate_pubkey(&params.input_mint, "input_mint")?;
    validate_pubkey(&params.output_mint, "output_mint")?;

    let source_token_account = associated_token_account(&params.user_wallet, &params.input_mint)
        .context("计算 Titan source token account 失败")?;
    let destination_token_account =
        associated_token_account(&params.user_wallet, &params.output_mint)
            .context("计算 Titan destination token account 失败")?;

    let mut accounts = Vec::with_capacity(params.bisonfi_pool_accounts.len() + 8);
    accounts.push(AccountMeta {
        pubkey: params.user_wallet.clone(),
        is_signer: true,
        is_writable: true,
    });
    accounts.push(AccountMeta {
        pubkey: TITAN_ROUTER_STATE_ACCOUNT.to_string(),
        is_signer: false,
        is_writable: true,
    });
    accounts.push(AccountMeta {
        pubkey: params.input_mint.clone(),
        is_signer: false,
        is_writable: false,
    });
    accounts.push(AccountMeta {
        pubkey: source_token_account.clone(),
        is_signer: false,
        is_writable: true,
    });
    accounts.push(AccountMeta {
        pubkey: params.output_mint.clone(),
        is_signer: false,
        is_writable: false,
    });
    accounts.push(AccountMeta {
        pubkey: destination_token_account.clone(),
        is_signer: false,
        is_writable: true,
    });
    accounts.push(AccountMeta {
        pubkey: TOKEN_PROGRAM_ID.to_string(),
        is_signer: false,
        is_writable: false,
    });
    accounts.push(AccountMeta {
        pubkey: TOKEN_PROGRAM_ID.to_string(),
        is_signer: false,
        is_writable: false,
    });

    let remap_captured_accounts = should_remap_captured_token_accounts();
    let mut contains_bisonfi_program = false;
    for account in &params.bisonfi_pool_accounts {
        validate_pubkey(&account.pubkey, "bisonfi_pool_accounts")?;
        if account.pubkey == BISONFI_PROGRAM_ID {
            contains_bisonfi_program = true;
        }
        let pubkey = if remap_captured_accounts {
            remap_captured_token_account(
                &account.pubkey,
                &source_token_account,
                &destination_token_account,
            )
        } else {
            account.pubkey.clone()
        };
        accounts.push(AccountMeta {
            pubkey,
            is_signer: account.pubkey != BISONFI_PROGRAM_ID && account.is_signer,
            is_writable: account.pubkey != BISONFI_PROGRAM_ID && account.is_writable,
        });
    }

    if !contains_bisonfi_program {
        bail!("Titan route 不包含 BisonFi program");
    }

    let data = titan_instruction_data(params)?;

    Ok(Instruction {
        program_id: TITAN_ROUTER_PROGRAM_ID.to_string(),
        accounts,
        data,
    })
}

pub fn is_titan_swap_route_v2_instruction(instruction: &Instruction) -> bool {
    if instruction.program_id != TITAN_ROUTER_PROGRAM_ID {
        return false;
    }

    decode_config_data(&instruction.data)
        .ok()
        .is_some_and(|data| data.len() >= 8 && data[0..8] == SWAP_ROUTE_V2_DISCRIMINATOR)
}

pub fn build_create_ata_instruction(
    payer_wallet: &str,
    owner_wallet: &str,
    mint: &str,
) -> Result<Instruction> {
    validate_pubkey(payer_wallet, "payer_wallet")?;
    validate_pubkey(owner_wallet, "owner_wallet")?;
    validate_pubkey(mint, "mint")?;

    let associated_account =
        associated_token_account(owner_wallet, mint).context("计算 Titan ATA 失败")?;

    Ok(Instruction {
        program_id: ASSOCIATED_TOKEN_PROGRAM_ID.to_string(),
        accounts: vec![
            AccountMeta {
                pubkey: payer_wallet.to_string(),
                is_signer: true,
                is_writable: true,
            },
            AccountMeta {
                pubkey: associated_account,
                is_signer: false,
                is_writable: true,
            },
            AccountMeta {
                pubkey: owner_wallet.to_string(),
                is_signer: false,
                is_writable: false,
            },
            AccountMeta {
                pubkey: mint.to_string(),
                is_signer: false,
                is_writable: false,
            },
            AccountMeta {
                pubkey: SYSTEM_PROGRAM_ID.to_string(),
                is_signer: false,
                is_writable: false,
            },
            AccountMeta {
                pubkey: TOKEN_PROGRAM_ID.to_string(),
                is_signer: false,
                is_writable: false,
            },
        ],
        data: general_purpose::STANDARD.encode([1u8]),
    })
}

fn remap_captured_token_account(
    pubkey: &str,
    source_token_account: &str,
    destination_token_account: &str,
) -> String {
    match pubkey {
        CAPTURED_USDC_SOURCE_TOKEN_ACCOUNT => source_token_account.to_string(),
        CAPTURED_WSOL_DESTINATION_TOKEN_ACCOUNT | CAPTURED_CBTC_DESTINATION_TOKEN_ACCOUNT => {
            destination_token_account.to_string()
        }
        _ => pubkey.to_string(),
    }
}

fn should_remap_captured_token_accounts() -> bool {
    std::env::var("TITAN_REMAP_CAPTURED_ACCOUNTS")
        .ok()
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            matches!(value.as_str(), "1" | "true" | "yes" | "on")
        })
}

fn titan_instruction_data(params: &TitanSwapParams) -> Result<String> {
    if let Some(raw) = params.raw_instruction_data_b64.as_deref() {
        let mut data = decode_config_data(raw).context("TITAN_SWAP_DATA_B64 解析失败")?;
        if data.len() < 16 {
            bail!("TITAN_SWAP_DATA_B64 长度不足，无法 patch amount");
        }
        if data[0..8] != SWAP_ROUTE_V2_DISCRIMINATOR {
            bail!("TITAN_SWAP_DATA_B64 不是 Titan SwapRouteV2 data");
        }
        data[8..16].copy_from_slice(&params.amount_in.to_le_bytes());
        return Ok(general_purpose::STANDARD.encode(data));
    }

    let Some(route_data_b64) = params.route_data_b64.as_deref() else {
        bail!("缺少 TITAN_SWAP_ROUTE_DATA_B64 或 TITAN_SWAP_DATA_B64，无法构建 Titan SwapRouteV2 data");
    };

    let route_data =
        decode_config_data(route_data_b64).context("TITAN_SWAP_ROUTE_DATA_B64 解析失败")?;

    let mut data = Vec::with_capacity(16 + route_data.len());
    data.extend_from_slice(&SWAP_ROUTE_V2_DISCRIMINATOR);
    data.extend_from_slice(&params.amount_in.to_le_bytes());
    data.extend_from_slice(&route_data);

    Ok(general_purpose::STANDARD.encode(data))
}

fn decode_config_data(value: &str) -> Result<Vec<u8>> {
    if let Ok(decoded) = general_purpose::STANDARD.decode(value) {
        return Ok(decoded);
    }
    if let Ok(decoded) = solana_sdk::bs58::decode(value).into_vec() {
        return Ok(decoded);
    }
    general_purpose::STANDARD
        .decode(value)
        .map_err(|err| anyhow!("不是合法 base64/bs58: {err}"))
}

fn associated_token_account(owner: &str, mint: &str) -> Result<String> {
    let owner = Pubkey::from_str(owner)?;
    let mint = Pubkey::from_str(mint)?;
    let token_program = Pubkey::from_str(TOKEN_PROGRAM_ID)?;
    let ata_program = Pubkey::from_str(ASSOCIATED_TOKEN_PROGRAM_ID)?;

    let (account, _) = Pubkey::find_program_address(
        &[owner.as_ref(), token_program.as_ref(), mint.as_ref()],
        &ata_program,
    );
    Ok(account.to_string())
}

fn validate_pubkey(value: &str, label: &str) -> Result<()> {
    Pubkey::from_str(value)
        .map(|_| ())
        .map_err(|err| anyhow!("{label} 非法 pubkey {value}: {err}"))
}
