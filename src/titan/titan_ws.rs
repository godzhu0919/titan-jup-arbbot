use std::{collections::HashMap, str::FromStr, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use solana_sdk::pubkey::Pubkey;
use tokio::time::timeout;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        http::HeaderValue,
        protocol::{frame::coding::CloseCode, CloseFrame, Message},
    },
};

use crate::jupiter::swap_instructions::{AccountMeta, Instruction};

const TITAN_SUBPROTOCOL: &str = "v1.api.titan.ag";
const MAX_ROUTE_WAIT_MESSAGES: usize = 32;

#[derive(Debug, Clone)]
pub struct TitanWsConfig {
    pub url: String,
    pub auth_bearer: Option<String>,
    pub timeout_ms: u64,
    pub providers: Option<Vec<String>>,
    pub dexes: Option<Vec<String>>,
    pub exclude_dexes: Option<Vec<String>>,
    pub quote_interval_ms: u64,
    pub quote_num_quotes: u32,
}

#[derive(Debug, Clone)]
pub struct TitanWsRoute {
    pub out_amount: u64,
    pub slippage_bps: u16,
    pub compute_units_safe: Option<u64>,
    pub route_name: String,
    pub instructions: Vec<Instruction>,
    pub address_lookup_table_addresses: Vec<String>,
}

pub async fn fetch_swap_route(
    config: &TitanWsConfig,
    user_public_key: &str,
    input_mint: &str,
    output_mint: &str,
    amount: u64,
    slippage_bps: u16,
) -> Result<TitanWsRoute> {
    let request = build_ws_request(&config.url, config.auth_bearer.as_deref())?;
    let (mut ws, _) = connect_async(request).await.context("连接 Titan WS 失败")?;

    let client_request = ClientRequest {
        id: 1,
        data: ClientRequestData::NewSwapQuoteStream(SwapQuoteRequest {
            swap: SwapParams {
                input_mint: BinaryPubkey::from_pubkey_str(input_mint)?,
                output_mint: BinaryPubkey::from_pubkey_str(output_mint)?,
                amount,
                swap_mode: Some(SwapMode::ExactIn),
                slippage_bps: Some(slippage_bps),
                dexes: config.dexes.clone(),
                exclude_dexes: config.exclude_dexes.clone(),
                only_direct_routes: Some(false),
                add_size_constraint: Some(true),
                size_constraint: None,
                providers: config.providers.clone(),
                accounts_limit_total: Some(256),
                accounts_limit_writable: Some(64),
            },
            transaction: TransactionParams {
                user_public_key: BinaryPubkey::from_pubkey_str(user_public_key)?,
                close_input_token_account: Some(false),
                create_output_token_account: Some(true),
            },
            update: Some(QuoteUpdateParams {
                interval_ms: Some(config.quote_interval_ms),
                num_quotes: Some(config.quote_num_quotes),
            }),
        }),
    };

    let payload = rmp_serde::encode::to_vec_named(&client_request)
        .context("编码 Titan NewSwapQuoteStream 请求失败")?;
    ws.send(Message::Binary(payload))
        .await
        .context("发送 Titan quote 请求失败")?;

    let wait = Duration::from_millis(config.timeout_ms.max(1));
    let result = timeout(wait, async {
        for _ in 0..MAX_ROUTE_WAIT_MESSAGES {
            let Some(message) = ws.next().await else {
                bail!("Titan WS 提前关闭");
            };
            let message = message.context("读取 Titan WS 消息失败")?;
            let Message::Binary(raw) = message else {
                continue;
            };

            let server_message: ServerMessage =
                rmp_serde::from_slice(&raw).context("解析 Titan WS MessagePack 响应失败")?;
            match server_message {
                ServerMessage::Response(response) if response.request_id == 1 => {}
                ServerMessage::Response(_) => {}
                ServerMessage::Error(err) => {
                    bail!(
                        "Titan WS 返回错误 request_id={} code={} message={}",
                        err.request_id,
                        err.code,
                        err.message
                    );
                }
                ServerMessage::StreamData(stream_data) => {
                    let StreamDataPayload::SwapQuotes(quotes) = stream_data.payload;
                    if let Some(route) = pick_best_route(quotes.quotes)? {
                        let _ = ws
                            .close(Some(CloseFrame {
                                code: CloseCode::Normal,
                                reason: "quote received".into(),
                            }))
                            .await;
                        return Ok(route);
                    }
                }
                ServerMessage::StreamEnd(stream_end) => {
                    bail!(
                        "Titan quote stream ended id={} error_code={:?} error_message={:?}",
                        stream_end.id,
                        stream_end.error_code,
                        stream_end.error_message
                    );
                }
            }
        }

        bail!("Titan WS 未在消息窗口内返回可执行 route")
    })
    .await
    .context("Titan WS quote 超时")?;

    result
}

fn build_ws_request(
    url: &str,
    auth_bearer: Option<&str>,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    let mut request = url
        .into_client_request()
        .with_context(|| format!("无效 Titan WS URL: {url}"))?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(TITAN_SUBPROTOCOL),
    );

    if let Some(token) = auth_bearer.filter(|value| !value.trim().is_empty()) {
        let value = HeaderValue::from_str(&format!("Bearer {}", token.trim()))
            .context("TITAN_AUTH_BEARER 不是合法 header")?;
        request.headers_mut().insert("Authorization", value);
    }

    Ok(request)
}

fn pick_best_route(quotes: HashMap<String, SwapRoute>) -> Result<Option<TitanWsRoute>> {
    let Some((provider, route)) = quotes
        .into_iter()
        .filter(|(_, route)| !route.instructions.is_empty())
        .max_by_key(|(_, route)| route.out_amount)
    else {
        return Ok(None);
    };

    let instructions = route
        .instructions
        .into_iter()
        .map(convert_instruction)
        .collect::<Result<Vec<_>>>()?;
    let address_lookup_table_addresses = route
        .address_lookup_tables
        .into_iter()
        .map(|pubkey| pubkey.to_base58())
        .collect::<Result<Vec<_>>>()?;
    let route_name = route
        .steps
        .iter()
        .map(|step| step.label.as_str())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(",");

    Ok(Some(TitanWsRoute {
        out_amount: route.out_amount,
        slippage_bps: route.slippage_bps,
        compute_units_safe: route.compute_units_safe,
        route_name: if route_name.is_empty() {
            provider
        } else {
            format!("{}:{}", provider, route_name)
        },
        instructions,
        address_lookup_table_addresses,
    }))
}

fn convert_instruction(instruction: WireInstruction) -> Result<Instruction> {
    Ok(Instruction {
        program_id: instruction.program_id.to_base58()?,
        accounts: instruction
            .accounts
            .into_iter()
            .map(convert_account_meta)
            .collect::<Result<Vec<_>>>()?,
        data: general_purpose::STANDARD.encode(instruction.data),
    })
}

fn convert_account_meta(account: WireAccountMeta) -> Result<AccountMeta> {
    Ok(AccountMeta {
        pubkey: account.pubkey.to_base58()?,
        is_signer: account.is_signer,
        is_writable: account.is_writable,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BinaryPubkey(#[serde(with = "serde_bytes")] Vec<u8>);

impl BinaryPubkey {
    fn from_pubkey_str(value: &str) -> Result<Self> {
        let pubkey = Pubkey::from_str(value).with_context(|| format!("非法 pubkey: {value}"))?;
        Ok(Self(pubkey.to_bytes().to_vec()))
    }

    fn to_base58(&self) -> Result<String> {
        if self.0.len() != 32 {
            bail!("Titan pubkey 长度错误: {}", self.0.len());
        }
        let bytes: [u8; 32] = self
            .0
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("Titan pubkey 长度错误: {}", self.0.len()))?;
        Ok(Pubkey::new_from_array(bytes).to_string())
    }
}

#[derive(Debug, Serialize)]
struct ClientRequest {
    id: u32,
    data: ClientRequestData,
}

#[derive(Debug, Serialize)]
enum ClientRequestData {
    NewSwapQuoteStream(SwapQuoteRequest),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SwapQuoteRequest {
    swap: SwapParams,
    transaction: TransactionParams,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<QuoteUpdateParams>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SwapParams {
    input_mint: BinaryPubkey,
    output_mint: BinaryPubkey,
    amount: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    swap_mode: Option<SwapMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slippage_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dexes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exclude_dexes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    only_direct_routes: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    add_size_constraint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_constraint: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    providers: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accounts_limit_total: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accounts_limit_writable: Option<u16>,
}

#[derive(Debug, Serialize)]
enum SwapMode {
    ExactIn,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransactionParams {
    user_public_key: BinaryPubkey,
    #[serde(skip_serializing_if = "Option::is_none")]
    close_input_token_account: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    create_output_token_account: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuoteUpdateParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    interval_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    num_quotes: Option<u32>,
}

#[derive(Debug, Deserialize)]
enum ServerMessage {
    Response(ResponseSuccess),
    Error(ResponseError),
    StreamData(StreamData),
    StreamEnd(StreamEnd),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResponseSuccess {
    request_id: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResponseError {
    request_id: u32,
    code: u32,
    message: String,
}

#[derive(Debug, Deserialize)]
struct StreamData {
    payload: StreamDataPayload,
}

#[derive(Debug, Deserialize)]
enum StreamDataPayload {
    SwapQuotes(SwapQuotes),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamEnd {
    id: u32,
    error_code: Option<u32>,
    error_message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SwapQuotes {
    quotes: HashMap<String, SwapRoute>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwapRoute {
    out_amount: u64,
    slippage_bps: u16,
    #[serde(default)]
    compute_units_safe: Option<u64>,
    #[serde(default)]
    steps: Vec<SwapStep>,
    #[serde(default)]
    instructions: Vec<WireInstruction>,
    #[serde(default)]
    address_lookup_tables: Vec<BinaryPubkey>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SwapStep {
    #[serde(default)]
    label: String,
}

#[derive(Debug, Deserialize)]
struct WireInstruction {
    #[serde(rename = "p")]
    program_id: BinaryPubkey,
    #[serde(rename = "a")]
    accounts: Vec<WireAccountMeta>,
    #[serde(rename = "d", with = "serde_bytes")]
    data: Vec<u8>,
}

#[derive(Debug, Deserialize)]
struct WireAccountMeta {
    #[serde(rename = "p")]
    pubkey: BinaryPubkey,
    #[serde(rename = "s")]
    is_signer: bool,
    #[serde(rename = "w")]
    is_writable: bool,
}
