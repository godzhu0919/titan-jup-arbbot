use solana_sdk::instruction::{AccountMeta, Instruction};
use solana_sdk::pubkey::Pubkey;
use std::str::FromStr;

// KLend Program程序ID (主网)
pub const KLEND_PROGRAM_ID: &str = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";

// 系统变量和Token程序地址
pub const SYSVAR_INFO_ADDRESS: &str = "Sysvar1nstructions1111111111111111111111111";
pub const TOKEN_PROGRAM_ADDRESS: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";

/// 闪电贷储备配置
struct ReserveConfig {
    lending_market: &'static str,
    lending_market_authority: &'static str,
    reserve: &'static str,
    reserve_liquidity_fee_receiver: &'static str,
    reserve_source_liquidity: &'static str,
    reserve_destination_liquidity: &'static str,
}

/// WSOL 储备配置 (主网)
const WSOL_RESERVE_CONFIG: ReserveConfig = ReserveConfig {
    lending_market: "H6rHXmXoCQvq8Ue81MqNh7ow5ysPa1dSozwW3PU1dDH6",
    lending_market_authority: "Dx8iy2o46sK1DzWbEcznqSKeLbLVeu7otkibA3WohGAj",
    reserve: "6gTJfuPHEg6uRAijRkMqNc9kan4sVZejKMxmvx2grT1p",
    reserve_liquidity_fee_receiver: "EQ7hw63aBS7aPQqXsoxaaBxiwbEzaAiY9Js6tCekkqxf",
    reserve_source_liquidity: "ywaaLvG7t1vXJo8sT3UzE8yzzZtxLM7Fmev64Jbooye",
    reserve_destination_liquidity: "ywaaLvG7t1vXJo8sT3UzE8yzzZtxLM7Fmev64Jbooye",
};

/// USDC 储备配置 (主网)
const USDC_RESERVE_CONFIG: ReserveConfig = ReserveConfig {
    lending_market: "EyV4jxSMd6vpuRgrxMFem7CKRhcB4Vv6WMRDtxPQNP4",
    lending_market_authority: "AWhtY3vXMecs5bJmEjE88Wo16bJLp2M13wNLMQx6oPA",
    reserve: "ALnjBHECcdBsSwgVJ6A8pFEZ15qxE5jJQriCXSKT3Bte",
    reserve_liquidity_fee_receiver: "Fybk988kdtbqffbxCQ87wDXa6vEiTKn7XXvDdTXgdqmm",
    reserve_source_liquidity: "4AjFBpm3xTpH1C7B2EAABSFkFYezE1JdkaQeNqi1KpRz",
    reserve_destination_liquidity: "4AjFBpm3xTpH1C7B2EAABSFkFYezE1JdkaQeNqi1KpRz",
};

/// 根据代币类型获取储备配置
fn get_reserve_config(token_type: TokenType) -> &'static ReserveConfig {
    match token_type {
        TokenType::WSOL => &WSOL_RESERVE_CONFIG,
        TokenType::USDC => &USDC_RESERVE_CONFIG,
    }
}

/// 构建闪电贷借款指令
///
/// # 参数
/// - `user_transfer_authority`: 用户转账授权（通常是用户的钱包地址）
/// - `user_destination_liquidity`: 用户的目标流动性账户
/// - `liquidity_amount`: 借款金额（以lamports为单位）
/// - `reserve_liquidity_mint`: 储备流动性代币的Mint地址（从环境变量KLEND_RESERVE_LIQUIDITY_MINT获取）
/// - `token_type`: 代币类型
///
/// # 返回
/// - 构建好的闪电贷借款指令
pub fn build_flash_borrow_instruction(
    user_transfer_authority: &Pubkey,
    user_destination_liquidity: &Pubkey,
    liquidity_amount: u64,
    reserve_liquidity_mint: &Pubkey,
    token_type: TokenType,
) -> Instruction {
    let program_id = Pubkey::from_str(KLEND_PROGRAM_ID).unwrap();
    let config = get_reserve_config(token_type);
    let lending_market_pubkey = Pubkey::from_str(config.lending_market).unwrap();
    let lending_market_authority_pubkey =
        Pubkey::from_str(config.lending_market_authority).unwrap();
    let reserve_pubkey = Pubkey::from_str(config.reserve).unwrap();
    let liquidity_fee_receiver_pubkey =
        Pubkey::from_str(config.reserve_liquidity_fee_receiver).unwrap();
    let source_liquidity_pubkey = Pubkey::from_str(config.reserve_source_liquidity).unwrap();
    let sysvar_info_pubkey = Pubkey::from_str(SYSVAR_INFO_ADDRESS).unwrap();
    let token_program_pubkey = Pubkey::from_str(TOKEN_PROGRAM_ADDRESS).unwrap();

    // 使用正确的discriminator
    let discriminator = [135, 231, 52, 167, 7, 52, 212, 193];

    let accounts = vec![
        AccountMeta::new(*user_transfer_authority, true), // 用户转账授权，需要签名
        AccountMeta::new_readonly(lending_market_authority_pubkey, false),
        AccountMeta::new_readonly(lending_market_pubkey, false),
        AccountMeta::new(reserve_pubkey, false),
        AccountMeta::new_readonly(*reserve_liquidity_mint, false),
        AccountMeta::new(source_liquidity_pubkey, false),
        AccountMeta::new(*user_destination_liquidity, false),
        AccountMeta::new(liquidity_fee_receiver_pubkey, false),
        AccountMeta::new_readonly(program_id, false), // 占位符，用于可选的referrerTokenState
        AccountMeta::new_readonly(program_id, false), // 占位符，用于可选的referrerAccount
        AccountMeta::new_readonly(sysvar_info_pubkey, false),
        AccountMeta::new_readonly(token_program_pubkey, false),
    ];

    let mut data = Vec::new();
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&liquidity_amount.to_le_bytes());

    Instruction::new_with_bytes(program_id, &data, accounts)
}

/// 构建闪电贷还款指令
///
/// # 参数
/// - `user_transfer_authority`: 用户转账授权（通常是用户的钱包地址）
/// - `user_source_liquidity`: 用户的源流动性账户
/// - `liquidity_amount`: 还款金额（以lamports为单位）
/// - `reserve_liquidity_mint`: 储备流动性代币的Mint地址（从环境变量KLEND_RESERVE_LIQUIDITY_MINT获取）
/// - `token_type`: 代币类型
///
/// # 返回
/// - 构建好的闪电贷还款指令
pub fn build_flash_repay_instruction(
    user_transfer_authority: &Pubkey,
    user_source_liquidity: &Pubkey,
    liquidity_amount: u64,
    reserve_liquidity_mint: &Pubkey,
    token_type: TokenType,
    borrow_instruction_index: u8, // 添加索引参数
) -> Instruction {
    let program_id = Pubkey::from_str(KLEND_PROGRAM_ID).unwrap();
    let config = get_reserve_config(token_type);
    let lending_market_pubkey = Pubkey::from_str(config.lending_market).unwrap();
    let lending_market_authority_pubkey =
        Pubkey::from_str(config.lending_market_authority).unwrap();
    let reserve_pubkey = Pubkey::from_str(config.reserve).unwrap();
    let liquidity_fee_receiver_pubkey =
        Pubkey::from_str(config.reserve_liquidity_fee_receiver).unwrap();
    let destination_liquidity_pubkey = Pubkey::from_str(config.reserve_source_liquidity).unwrap();
    let sysvar_info_pubkey = Pubkey::from_str(SYSVAR_INFO_ADDRESS).unwrap();
    let token_program_pubkey = Pubkey::from_str(TOKEN_PROGRAM_ADDRESS).unwrap();

    // 使用正确的discriminator
    let discriminator = [185, 117, 0, 203, 96, 245, 180, 186];

    let accounts = vec![
        AccountMeta::new(*user_transfer_authority, true), // 用户转账授权，需要签名
        AccountMeta::new_readonly(lending_market_authority_pubkey, false),
        AccountMeta::new_readonly(lending_market_pubkey, false),
        AccountMeta::new(reserve_pubkey, false),
        AccountMeta::new_readonly(*reserve_liquidity_mint, false),
        AccountMeta::new(destination_liquidity_pubkey, false),
        AccountMeta::new(*user_source_liquidity, false),
        AccountMeta::new(liquidity_fee_receiver_pubkey, false),
        AccountMeta::new_readonly(program_id, false), // 占位符，用于可选的referrerTokenState
        AccountMeta::new_readonly(program_id, false), // 占位符，用于可选的referrerAccount
        AccountMeta::new_readonly(sysvar_info_pubkey, false),
        AccountMeta::new_readonly(token_program_pubkey, false),
    ];

    let mut data = Vec::new();
    data.extend_from_slice(&discriminator);
    data.extend_from_slice(&liquidity_amount.to_le_bytes());
    data.push(borrow_instruction_index); //
    Instruction::new_with_bytes(program_id, &data, accounts)
}

/// 代币类型枚举
#[derive(Debug, Clone, Copy)]
pub enum TokenType {
    /// WSOL 代币
    WSOL,
    /// USDC 代币
    USDC,
}

/// 根据代币类型获取储备流动性代币的Mint地址
///
/// # 参数
/// - `token_type`: 代币类型
///
/// # 返回
/// - 储备流动性代币的Mint地址
pub fn get_reserve_liquidity_mint(token_type: TokenType) -> Pubkey {
    match token_type {
        TokenType::WSOL => Pubkey::from_str("So11111111111111111111111111111111111111112").unwrap(),
        TokenType::USDC => {
            Pubkey::from_str("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v").unwrap()
        }
    }
}

/// 根据代币类型和用户钱包地址计算关联的代币账户地址
///
/// # 参数
/// - `user_wallet`: 用户钱包地址
/// - `token_type`: 代币类型
///
/// # 返回
/// - 用户的代币账户地址
pub fn get_user_token_account(user_wallet: &Pubkey, token_type: TokenType) -> Pubkey {
    // 系统变量和Token程序地址
    let token_program_pubkey = Pubkey::from_str(TOKEN_PROGRAM_ADDRESS).unwrap();
    let associated_token_program_pubkey =
        Pubkey::from_str("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL").unwrap();

    let mint = get_reserve_liquidity_mint(token_type);
    let (token_account, _) = Pubkey::find_program_address(
        &[
            user_wallet.as_ref(),
            token_program_pubkey.as_ref(),
            mint.as_ref(),
        ],
        &associated_token_program_pubkey,
    );
    token_account
}

/// 构建闪电贷借款指令（统一接口）
///
/// # 参数
/// - `user_wallet`: 用户钱包地址
/// - `token_type`: 代币类型
/// - `amount`: 借款金额（根据代币类型使用相应的最小单位）
///
/// # 返回
/// - 构建好的闪电贷借款指令
pub fn build_flash_borrow(user_wallet: &Pubkey, token_type: TokenType, amount: u64) -> Instruction {
    let reserve_liquidity_mint = get_reserve_liquidity_mint(token_type);
    let user_token_account = get_user_token_account(user_wallet, token_type);

    build_flash_borrow_instruction(
        user_wallet,
        &user_token_account,
        amount,
        &reserve_liquidity_mint,
        token_type,
    )
}

/// 构建闪电贷还款指令（统一接口）
///
/// # 参数
/// - `user_wallet`: 用户钱包地址
/// - `token_type`: 代币类型
/// - `amount`: 还款金额（根据代币类型使用相应的最小单位）
///
/// # 返回
/// - 构建好的闪电贷还款指令
// 修改 build_flash_repay 函数
pub fn build_flash_repay(
    user_wallet: &Pubkey,
    token_type: TokenType,
    amount: u64,
    borrow_instruction_index: u8,
) -> Instruction {
    let reserve_liquidity_mint = get_reserve_liquidity_mint(token_type);
    let user_token_account = get_user_token_account(user_wallet, token_type);

    build_flash_repay_instruction(
        user_wallet,
        &user_token_account,
        amount,
        &reserve_liquidity_mint,
        token_type,
        borrow_instruction_index, // 传递索引
    )
}

pub fn getRepayAmount(amount: u64) -> u64 {
    // 还款金额 = 借款金额 + 费用 (费用为借款金额的0.001%)
    let fee = amount * 1 / 100000; // 0.001%的费用
    let repay_amount = amount + fee;
    repay_amount
}
