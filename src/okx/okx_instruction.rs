use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::jupiter::swap_instructions::{AccountMeta, Instruction};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OkxAccountMeta {
    pub pubkey: String,
    pub is_signer: bool,
    pub is_writable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OkxInstruction {
    pub program_id: String,
    #[serde(default)]
    pub accounts: Vec<OkxAccountMeta>,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OkxSwapInstructionData {
    #[serde(default)]
    pub instruction_lists: Vec<OkxInstruction>,
    #[serde(default)]
    pub compute_budget_instructions: Vec<OkxInstruction>,
    #[serde(default)]
    pub address_lookup_table_accounts: Vec<String>,
    #[serde(default)]
    pub address_lookup_table_account: Vec<String>,
    #[serde(default)]
    pub raw_json: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct OkxInstructionSet {
    pub instructions: Vec<Instruction>,
    pub address_lookup_table_addresses: Vec<String>,
}

pub fn decode_instruction_data(data: &str) -> Result<Vec<u8>> {
    if looks_like_base64(data) {
        if let Ok(decoded) = general_purpose::STANDARD.decode(data) {
            return Ok(decoded);
        }
    }

    if let Ok(decoded) = solana_sdk::bs58::decode(data).into_vec() {
        return Ok(decoded);
    }

    if let Ok(decoded) = general_purpose::STANDARD.decode(data) {
        return Ok(decoded);
    }

    Err(anyhow!("无法解析 instruction data"))
}

pub fn normalize_okx_instruction_data(data: OkxSwapInstructionData) -> Result<OkxInstructionSet> {
    let mut instructions = Vec::with_capacity(
        data.compute_budget_instructions
            .len()
            .saturating_add(data.instruction_lists.len()),
    );

    for ix in data.compute_budget_instructions {
        instructions.push(convert_instruction(ix)?);
    }
    for ix in data.instruction_lists {
        instructions.push(convert_instruction(ix)?);
    }

    let mut address_lookup_table_addresses = data.address_lookup_table_accounts;
    if address_lookup_table_addresses.is_empty() {
        address_lookup_table_addresses = data.address_lookup_table_account;
    }

    Ok(OkxInstructionSet {
        instructions,
        address_lookup_table_addresses,
    })
}

fn convert_instruction(ix: OkxInstruction) -> Result<Instruction> {
    let data = decode_instruction_data(&ix.data)
        .with_context(|| format!("OKX instruction data 解析失败，programId={}", ix.program_id))?;

    let accounts = ix
        .accounts
        .into_iter()
        .map(|a| AccountMeta {
            pubkey: a.pubkey,
            is_signer: a.is_signer,
            is_writable: a.is_writable,
        })
        .collect();

    Ok(Instruction {
        program_id: ix.program_id,
        accounts,
        data: general_purpose::STANDARD.encode(data),
    })
}

fn looks_like_base64(value: &str) -> bool {
    value.contains('=') || value.contains('+') || value.contains('/')
}

#[cfg(test)]
mod tests {
    use super::decode_instruction_data;

    #[test]
    fn decodes_base64_and_bs58() {
        let base64_value = "AQID";
        let bs58_value = "Ldp";
        assert_eq!(
            decode_instruction_data(base64_value).unwrap(),
            vec![1, 2, 3]
        );
        assert_eq!(decode_instruction_data(bs58_value).unwrap(), vec![1, 2, 3]);
    }
}
