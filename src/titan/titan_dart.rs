use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::sleep;

use crate::jupiter::swap_instructions::Instruction;

const DEFAULT_DART_BASE_URL: &str = "https://api.titan.exchange/dart";

static DART_LAST_REQUEST: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct TitanDartConfig {
    pub base_url: String,
    pub auth_bearer: Option<String>,
    pub api_key: Option<String>,
    pub timeout_ms: u64,
    pub min_interval_ms: u64,
    pub compute_unit_price: Option<u64>,
    pub include_dexes: Option<Vec<String>>,
    pub exclude_dexes: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct TitanDartRoute {
    pub out_amount: u64,
    pub input_amount: u64,
    pub slippage_bps: u16,
    pub provider: String,
    pub instructions: Vec<Instruction>,
    pub address_lookup_table_addresses: Vec<String>,
}

pub async fn fetch_dart_swap(
    config: &TitanDartConfig,
    user_public_key: &str,
    input_mint: &str,
    output_mint: &str,
    amount: u64,
    slippage_bps: u16,
) -> Result<TitanDartRoute> {
    rate_limit(config.min_interval_ms).await;

    let client = Client::builder()
        .timeout(Duration::from_millis(config.timeout_ms.max(1)))
        .build()
        .context("build Titan DART HTTP client failed")?;

    let request = DartSwapRequest {
        input_mint,
        output_mint,
        amount: amount.to_string(),
        user_public_key,
        slippage_bps: Some(slippage_bps),
        compute_unit_price: config.compute_unit_price,
        include_dexes: config.include_dexes.as_deref(),
        exclude_dexes: config.exclude_dexes.as_deref(),
    };

    let url = format!("{}/swap", config.base_url.trim_end_matches('/'));
    let mut builder = client.post(url).json(&request);
    if let Some(token) = config
        .auth_bearer
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        builder = builder.bearer_auth(token);
    } else if let Some(api_key) = config
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        builder = builder.header("X-API-Key", api_key);
    }
    let response = builder.send().await?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();

    if !status.is_success() {
        let message = serde_json::from_str::<DartErrorResponse>(&text)
            .ok()
            .and_then(|value| value.error)
            .unwrap_or_else(|| text.chars().take(512).collect());
        return Err(dart_status_error(status, message));
    }

    let response: DartSwapResponse =
        serde_json::from_str(&text).context("parse Titan DART /swap response failed")?;
    let out_amount = response
        .output_amount
        .parse::<u64>()
        .context("parse Titan DART outputAmount failed")?;
    let input_amount = response
        .input_amount
        .parse::<u64>()
        .context("parse Titan DART inputAmount failed")?;

    Ok(TitanDartRoute {
        out_amount,
        input_amount,
        slippage_bps: response.slippage_bps,
        provider: response.provider,
        instructions: response.instructions,
        address_lookup_table_addresses: response.address_lookup_tables,
    })
}

async fn rate_limit(min_interval_ms: u64) {
    let min_interval = Duration::from_millis(min_interval_ms.max(1));
    let lock = DART_LAST_REQUEST.get_or_init(|| Mutex::new(None));
    let mut last_request = lock.lock().await;
    if let Some(last) = *last_request {
        let elapsed = last.elapsed();
        if elapsed < min_interval {
            sleep(min_interval - elapsed).await;
        }
    }
    *last_request = Some(Instant::now());
}

fn dart_status_error(status: StatusCode, message: String) -> anyhow::Error {
    match status {
        StatusCode::NOT_FOUND => anyhow!("Titan DART no route: {message}"),
        StatusCode::TOO_MANY_REQUESTS => anyhow!("Titan DART rate limited: {message}"),
        StatusCode::BAD_REQUEST => anyhow!("Titan DART bad request: {message}"),
        _ => anyhow!("Titan DART HTTP {}: {}", status.as_u16(), message),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DartSwapRequest<'a> {
    input_mint: &'a str,
    output_mint: &'a str,
    amount: String,
    user_public_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    slippage_bps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    compute_unit_price: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_dexes: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exclude_dexes: Option<&'a [String]>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DartSwapResponse {
    output_amount: String,
    input_amount: String,
    provider: String,
    slippage_bps: u16,
    instructions: Vec<Instruction>,
    #[serde(default, alias = "addressLookupTableAddresses")]
    address_lookup_tables: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct DartErrorResponse {
    error: Option<String>,
}

impl TitanDartConfig {
    pub fn from_env() -> Option<Self> {
        if env_bool("TITAN_DART_DISABLE") || env_bool("TITAN_DISABLE_DART") {
            return None;
        }
        if !env_bool("TITAN_ENABLE_DART")
            && !env_bool("TITAN_DART_ENABLE")
            && !env_bool("TITAN_PREFER_DART")
            && !env_bool("TITAN_DART_FIRST")
            && non_empty_env("TITAN_DART_BASE_URL").is_none()
            && non_empty_env("TITAN_DART_AUTH_BEARER").is_none()
            && non_empty_env("TITAN_DART_API_KEY").is_none()
        {
            return None;
        }

        Some(Self {
            base_url: non_empty_env("TITAN_DART_BASE_URL")
                .unwrap_or_else(|| DEFAULT_DART_BASE_URL.to_string()),
            auth_bearer: non_empty_env("TITAN_DART_AUTH_BEARER"),
            api_key: non_empty_env("TITAN_DART_API_KEY"),
            timeout_ms: parse_env_u64("TITAN_DART_TIMEOUT_MS").unwrap_or(1500),
            min_interval_ms: parse_env_u64("TITAN_DART_MIN_INTERVAL_MS").unwrap_or(10),
            compute_unit_price: Some(parse_env_u64("TITAN_DART_COMPUTE_UNIT_PRICE").unwrap_or(0)),
            include_dexes: parse_env_csv("TITAN_DART_INCLUDE_DEXES"),
            exclude_dexes: parse_env_csv("TITAN_DART_EXCLUDE_DEXES"),
        })
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_env_u64(key: &str) -> Option<u64> {
    non_empty_env(key)?.parse().ok()
}

fn parse_env_csv(key: &str) -> Option<Vec<String>> {
    non_empty_env(key)
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|values| !values.is_empty())
}

fn env_bool(key: &str) -> bool {
    non_empty_env(key).is_some_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}
