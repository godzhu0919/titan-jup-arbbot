use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::{Client, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::warn;

use super::okx_auth::OkxAuth;
use super::okx_instruction::OkxSwapInstructionData;

const OKX_BASE_URL: &str = "https://web3.okx.com";
const QUOTE_PATH: &str = "/api/v6/dex/aggregator/quote";
const SWAP_INSTRUCTION_PATH: &str = "/api/v6/dex/aggregator/swap-instruction";

#[derive(Clone)]
pub struct OkxClient {
    base_url: String,
    http: Client,
    auth: OkxAuth,
    max_retries: usize,
}

#[derive(Debug, Clone)]
pub struct OkxQuoteRequest {
    pub chain_index: u16,
    pub from_token_address: String,
    pub to_token_address: String,
    pub amount: u64,
}

#[derive(Debug, Clone)]
pub struct OkxSwapInstructionRequest {
    pub chain_index: u16,
    pub from_token_address: String,
    pub to_token_address: String,
    pub amount: u64,
    pub user_wallet_address: String,
    pub slippage_percent: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkxQuote {
    pub from_token_amount: String,
    pub to_token_amount: String,
    #[serde(default)]
    pub price_impact_percent: String,
    #[serde(default)]
    pub dex_router_list: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct OkxApiEnvelope {
    code: String,
    msg: String,
    #[serde(default)]
    data: Value,
}

impl OkxClient {
    pub fn from_env(timeout_ms: u64, max_retries: usize) -> Result<Self> {
        let auth = OkxAuth::from_env()?;
        let http = Client::builder()
            .timeout(Duration::from_millis(timeout_ms.max(1)))
            .pool_max_idle_per_host(8)
            .build()
            .context("初始化 OKX HTTP 客户端失败")?;

        Ok(Self {
            base_url: OKX_BASE_URL.to_string(),
            http,
            auth,
            max_retries,
        })
    }

    pub async fn quote(&self, req: &OkxQuoteRequest) -> Result<OkxQuote> {
        let params = vec![
            ("chainIndex", req.chain_index.to_string()),
            ("fromTokenAddress", req.from_token_address.clone()),
            ("toTokenAddress", req.to_token_address.clone()),
            ("amount", req.amount.to_string()),
            ("swapMode", "exactIn".to_string()),
        ];
        let body = self.get_json(QUOTE_PATH, &params).await?;
        parse_first_from_array(body, "OKX quote")
    }

    pub async fn swap_instruction(
        &self,
        req: &OkxSwapInstructionRequest,
    ) -> Result<OkxSwapInstructionData> {
        let params = vec![
            ("chainIndex", req.chain_index.to_string()),
            ("fromTokenAddress", req.from_token_address.clone()),
            ("toTokenAddress", req.to_token_address.clone()),
            ("amount", req.amount.to_string()),
            ("userWalletAddress", req.user_wallet_address.clone()),
            ("slippagePercent", req.slippage_percent.to_string()),
            ("swapMode", "exactIn".to_string()),
        ];
        let value = self.get_json(SWAP_INSTRUCTION_PATH, &params).await?;
        let mut data: OkxSwapInstructionData =
            serde_json::from_value(value.clone()).context("解析 OKX swap-instruction 失败")?;
        data.raw_json = Some(value);
        Ok(data)
    }

    async fn get_json(&self, path: &str, params: &[(&str, String)]) -> Result<Value> {
        let mut last_err: Option<anyhow::Error> = None;

        for attempt in 0..self.max_retries {
            match self.get_json_once(path, params).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    let retryable = is_retryable_okx_error(&err);
                    warn!(
                        attempt = attempt + 1,
                        max_retries = self.max_retries,
                        retryable,
                        error = %err,
                        "OKX request failed"
                    );
                    if !retryable {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("OKX request failed without error")))
    }

    async fn get_json_once(&self, path: &str, params: &[(&str, String)]) -> Result<Value> {
        let mut url = Url::parse(&format!("{}{}", self.base_url, path))
            .with_context(|| format!("解析 OKX URL 失败: {path}"))?;
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in params {
                pairs.append_pair(key, value);
            }
        }
        let request_path = if let Some(query) = url.query() {
            format!("{}?{}", path, query)
        } else {
            path.to_string()
        };

        let headers = self.auth.signed_headers("GET", &request_path, "")?;
        let response = headers
            .apply(self.http.get(url))
            .send()
            .await
            .context("OKX HTTP 请求失败")?;

        let status = response.status();
        let text = response.text().await.context("读取 OKX 响应失败")?;
        if !status.is_success() {
            return Err(anyhow!(
                "OKX HTTP 状态异常 status={} body={}",
                status.as_u16(),
                truncate_body(&text)
            ));
        }

        let envelope: OkxApiEnvelope =
            serde_json::from_str(&text).context("解析 OKX 响应 envelope 失败")?;
        if envelope.code != "0" {
            return Err(anyhow!(
                "OKX API error code={} msg={}",
                envelope.code,
                envelope.msg
            ));
        }

        Ok(envelope.data)
    }
}

fn truncate_body(text: &str) -> String {
    const MAX_LEN: usize = 1000;
    let compact = text.replace(['\n', '\r'], " ");
    if compact.chars().count() <= MAX_LEN {
        compact
    } else {
        format!(
            "{}...<truncated>",
            compact.chars().take(MAX_LEN).collect::<String>()
        )
    }
}

fn is_retryable_okx_error(err: &anyhow::Error) -> bool {
    let text = err.to_string();
    !(text.contains("OKX HTTP 状态异常 status=400")
        || text.contains("OKX HTTP 状态异常 status=401")
        || text.contains("OKX HTTP 状态异常 status=403")
        || text.contains("OKX HTTP 状态异常 status=404")
        || text.contains("OKX API error code="))
}

fn parse_first_from_array<T>(value: Value, label: &str) -> Result<T>
where
    T: DeserializeOwned,
{
    match value {
        Value::Array(mut arr) => {
            let first = arr
                .drain(..)
                .next()
                .ok_or_else(|| anyhow!("{label} 返回空 data"))?;
            serde_json::from_value(first).with_context(|| format!("解析 {label} item 失败"))
        }
        other => serde_json::from_value(other).with_context(|| format!("解析 {label} 对象失败")),
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OkxSwapRequestDebugView {
    pub chain_index: u16,
    pub from_token_address: String,
    pub to_token_address: String,
    pub amount: u64,
    pub user_wallet_address: String,
    pub slippage_percent: f64,
}
