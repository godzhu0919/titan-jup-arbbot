use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose, Engine as _};
use serde_json::{json, Value};

const ROUTE_DISCRIMINATOR: [u8; 8] = [229, 23, 203, 151, 122, 227, 173, 42];

#[derive(Debug, Clone, Copy)]
pub enum Side {
    Bid,
    Ask,
}

#[derive(Debug, Clone)]
pub enum Swap {
    Saber,
    TokenSwap,
    Raydium,
    SolFi,
    StabbleStableSwap,
    RaydiumClmm,
    ZeroFi,
    AlphaQ { a_to_b: bool },
    Aquifer,
    Manifest { side: Side },
}

#[derive(Debug, Clone)]
pub struct RoutePlanStep {
    pub swap: Swap,
    pub percent: u8,
    pub input_index: u8,
    pub output_index: u8,
}

#[derive(Debug, Clone)]
pub struct RouteArgs {
    pub route_plan: Vec<RoutePlanStep>,
    pub in_amount: u64,
    pub quoted_out_amount: u64,
    pub slippage_bps: u16,
    pub platform_fee_bps: u8,
}

/// 根据传入参数构造一个类 quoteResponse 的 JSON 对象。
pub fn default_hardcoded_quote_response(
    input_mint: &str,
    in_amount: u64,
    output_mint: &str,
    out_amount: u64,
    slippage_bps: u16,
    route_plan: Value,
) -> Value {
    json!({
      "inputMint": input_mint,
      "inAmount": in_amount.to_string(),
      "outputMint": output_mint,
      "outAmount": out_amount.to_string(),
      "otherAmountThreshold": out_amount.to_string(),
      "swapMode": "ExactIn",
      "slippageBps": slippage_bps,
      "platformFee": null,
      "routePlan": route_plan
    })
}

/// 不依赖 IDL，将 quoteResponse JSON 转为内部 RouteArgs。
pub fn build_route_args_from_quote_response_no_idl(quote_response: &Value) -> Result<RouteArgs> {
    let route_plan = quote_response
        .get("routePlan")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("quoteResponse.routePlan 必须是非空数组"))?;

    let mut mint_index: Vec<&str> = Vec::with_capacity(route_plan.len() + 1);
    let mut next_index: u8 = 0;
    let mut normalized = Vec::with_capacity(route_plan.len());

    for (idx, step) in route_plan.iter().enumerate() {
        let info = step
            .get("swapInfo")
            .ok_or_else(|| anyhow!("routePlan[{idx}] 缺少 swapInfo"))?;
        let input_mint = info
            .get("inputMint")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("routePlan[{idx}] 缺少 inputMint"))?;
        let output_mint = info
            .get("outputMint")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("routePlan[{idx}] 缺少 outputMint"))?;

        let input_index = if let Some(pos) = mint_index.iter().position(|m| *m == input_mint) {
            pos as u8
        } else {
            let cur = next_index;
            next_index = next_index
                .checked_add(1)
                .ok_or_else(|| anyhow!("routePlan 中唯一 mint 数量过多"))?;
            mint_index.push(input_mint);
            cur
        };

        let output_index = if let Some(pos) = mint_index.iter().position(|m| *m == output_mint) {
            pos as u8
        } else {
            let cur = next_index;
            next_index = next_index
                .checked_add(1)
                .ok_or_else(|| anyhow!("routePlan 中唯一 mint 数量过多"))?;
            mint_index.push(output_mint);
            cur
        };

        let explicit = info.get("swapVariant").and_then(Value::as_str);
        let label = info.get("label").and_then(Value::as_str);
        let variant = explicit
            .or_else(|| match label {
                Some(v) => {
                    let label_no_space: String = v.chars().filter(|c| !c.is_whitespace()).collect();
                    if label_no_space.eq_ignore_ascii_case("RaydiumCLMM") {
                        Some("RaydiumClmm")
                    } else if label_no_space.eq_ignore_ascii_case("StabbleStableSwap") {
                        Some("StabbleStableSwap")
                    } else {
                        Some(v)
                    }
                }
                None => None,
            })
            .ok_or_else(|| {
                anyhow!("不支持的 swap 变体: label={label:?}, swapVariant={explicit:?}")
            })?;
        let variant_norm: String = variant
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();

        let swap = match variant_norm.as_str() {
            "manifest" => {
                let side = match info
                    .get("side")
                    .and_then(Value::as_str)
                    .unwrap_or("Bid")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "bid" => Side::Bid,
                    "ask" => Side::Ask,
                    other => bail!("不支持的 Manifest.side: {other}"),
                };
                Swap::Manifest { side }
            }
            "alphaq" => {
                let a_to_b = info
                    .get("a_to_b")
                    .or_else(|| info.get("aToB"))
                    .and_then(Value::as_bool)
                    .ok_or_else(|| anyhow!("AlphaQ 需要 swapInfo.a_to_b 布尔值"))?;
                Swap::AlphaQ { a_to_b }
            }
            "saber" => Swap::Saber,
            "tokenswap" => Swap::TokenSwap,
            "raydium" => Swap::Raydium,
            "solfi" => Swap::SolFi,
            "stabblestableswap" => Swap::StabbleStableSwap,
            "raydiumclmm" => Swap::RaydiumClmm,
            "zerofi" => Swap::ZeroFi,
            "aquifer" => Swap::Aquifer,
            other => bail!("不支持的 swap 变体: {other}"),
        };

        let percent_u64 = step
            .get("percent")
            .ok_or_else(|| anyhow!("缺少字段: percent"))
            .and_then(parse_u64)?;
        let percent = u8::try_from(percent_u64).map_err(|_| anyhow!("u8 溢出: {percent_u64}"))?;

        normalized.push(RoutePlanStep {
            swap,
            percent,
            input_index,
            output_index,
        });
    }

    let in_amount = quote_response
        .get("inAmount")
        .ok_or_else(|| anyhow!("缺少字段: inAmount"))
        .and_then(parse_u64)?;

    let quoted_out_amount = match quote_response.get("quotedOutAmount") {
        Some(v) => parse_u64(v)?,
        None => quote_response
            .get("outAmount")
            .ok_or_else(|| anyhow!("缺少字段: outAmount"))
            .and_then(parse_u64)?,
    };

    let slippage_bps = match quote_response.get("slippageBps") {
        Some(v) => {
            let n = parse_u64(v)?;
            u16::try_from(n).map_err(|_| anyhow!("u16 溢出: {n}"))?
        }
        None => 0,
    };

    let platform_fee_bps = match quote_response
        .get("platformFee")
        .and_then(|v| v.get("feeBps"))
    {
        Some(v) => {
            let n = parse_u64(v)?;
            u8::try_from(n).map_err(|_| anyhow!("u8 溢出: {n}"))?
        }
        None => 0,
    };

    Ok(RouteArgs {
        route_plan: normalized,
        in_amount,
        quoted_out_amount,
        slippage_bps,
        platform_fee_bps,
    })
}

/// 将 RouteArgs 编码为 Jupiter `route` 指令的 base64 data。
pub fn encode_route_data(route_args: &RouteArgs) -> Result<String> {
    let mut steps_len = 0usize;
    for step in &route_args.route_plan {
        steps_len += 1 + 3;
        if matches!(step.swap, Swap::AlphaQ { .. } | Swap::Manifest { .. }) {
            steps_len += 1;
        }
    }

    let mut out = Vec::with_capacity(8 + 4 + 8 + 8 + 2 + 1 + steps_len);
    out.extend_from_slice(&ROUTE_DISCRIMINATOR);
    out.extend_from_slice(&(route_args.route_plan.len() as u32).to_le_bytes());

    for step in &route_args.route_plan {
        match step.swap {
            Swap::Saber => out.push(0),
            Swap::TokenSwap => out.push(3),
            Swap::Raydium => out.push(7),
            Swap::RaydiumClmm => out.push(26),
            Swap::StabbleStableSwap => out.push(56),
            Swap::SolFi => out.push(61),
            Swap::ZeroFi => out.push(67),
            Swap::Aquifer => out.push(96),
            Swap::AlphaQ { a_to_b } => {
                out.push(104);
                out.push(u8::from(a_to_b));
            }
            Swap::Manifest { side } => {
                out.push(116);
                out.push(match side {
                    Side::Bid => 0,
                    Side::Ask => 1,
                });
            }
        }

        out.push(step.percent);
        out.push(step.input_index);
        out.push(step.output_index);
    }

    out.extend_from_slice(&route_args.in_amount.to_le_bytes());
    out.extend_from_slice(&route_args.quoted_out_amount.to_le_bytes());
    out.extend_from_slice(&route_args.slippage_bps.to_le_bytes());
    out.push(route_args.platform_fee_bps);

    Ok(general_purpose::STANDARD.encode(out))
}

/// 将 JSON 值解析为 u64（支持字符串或数字）。
fn parse_u64(v: &Value) -> Result<u64> {
    match v {
        Value::String(s) => s.parse::<u64>().map_err(|_| anyhow!("无效的 u64: {s}")),
        Value::Number(n) => n.as_u64().ok_or_else(|| anyhow!("无效的 u64 数字: {n}")),
        _ => bail!("无效的 u64 值: {v}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造单测使用的最小 routePlan 样本。
    fn sample_route_plan() -> Value {
        json!([
            {
                "swapInfo": {
                    "ammKey": "58KYpdKJxKNHLzRVBfZQRA3srgWKpsiXopttNewzNVvJ",
                    "label": "ZeroFi",
                    "inputMint": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                    "outputMint": "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
                    "inAmount": "400000000",
                    "outAmount": "400019188",
                    "outAmountAfterSlippage": "400019188"
                },
                "percent": 100,
                "bps": null
            }
        ])
    }

    #[test]
    /// 验证 quote 到 route-data(base64) 的编码流程并打印结果。
    fn encode_from_default_quote_works() -> Result<()> {
        let quote = default_hardcoded_quote_response(
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
            400_000_000,
            "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
            400_019_188,
            0,
            sample_route_plan(),
        );
        let route_args = build_route_args_from_quote_response_no_idl(&quote)?;
        let base64_data = encode_route_data(&route_args)?;
        println!("route_data_base64={base64_data}");
        assert!(!base64_data.is_empty());
        Ok(())
    }
}
