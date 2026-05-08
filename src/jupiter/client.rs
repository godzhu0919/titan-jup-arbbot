use anyhow::{bail, Context, Result};
use reqwest::{Client, StatusCode};
use serde::{de::DeserializeOwned, Serialize};
use tokio::time::{sleep, Duration};
use tracing::warn;

use super::quote::{QuoteQuery, QuoteResponse};
use super::swap::{SwapRequest, SwapResponse};
use super::swap_instructions::{SwapInstructionsRequest, SwapInstructionsResponse};

/// Metis/Jupiter API 客户端（复用连接池）
#[derive(Clone)]
pub struct JupiterClient {
    base_url: String,
    http: Client,
}

impl JupiterClient {
    /// 创建客户端（会初始化带连接池的 reqwest::Client）
    #[allow(dead_code)]
    pub fn new(base_url: impl Into<String>) -> Result<Self> {
        Self::with_pool(base_url, 8, 10)
    }

    /// 创建客户端并自定义连接池大小
    pub fn with_pool(
        base_url: impl Into<String>,
        pool_max_idle_per_host: usize,
        timeout_secs: u64,
    ) -> Result<Self> {
        let http = Client::builder()
            .pool_max_idle_per_host(pool_max_idle_per_host)
            .timeout(std::time::Duration::from_secs(timeout_secs))
            .build()?;

        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        })
    }

    /// 复用外部构建好的 HTTP 客户端（便于自定义超时、代理等）
    #[allow(dead_code)]
    pub fn with_http(base_url: impl Into<String>, http: Client) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    /// /quote 请求
    pub async fn quote(&self, query: &QuoteQuery) -> Result<QuoteResponse> {
        let qs = serde_qs::to_string(query)?;
        let url = format!("{}?{}", self.endpoint("quote"), qs);

        let attempts = metis_http_retries().saturating_add(1).max(1);
        for attempt in 1..=attempts {
            match self.http.get(&url).send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        return resp
                            .json::<QuoteResponse>()
                            .await
                            .with_context(|| format!("Metis /quote 解析失败 url={url}"));
                    }

                    let status = resp.status();
                    let body = response_body(resp).await;
                    let message = format!(
                        "Metis /quote 返回 {} attempt={}/{} url={} body={}",
                        status,
                        attempt,
                        attempts,
                        url,
                        truncate_body(&body)
                    );
                    if is_retryable_metis_status(status) && attempt < attempts {
                        warn!("{message}; retrying");
                        sleep(metis_retry_delay()).await;
                        continue;
                    }
                    bail!(message);
                }
                Err(err) => {
                    let message = format!(
                        "Metis /quote 请求失败 attempt={}/{} url={} error={}",
                        attempt, attempts, url, err
                    );
                    if is_retryable_reqwest_error(&err) && attempt < attempts {
                        warn!("{message}; retrying");
                        sleep(metis_retry_delay()).await;
                        continue;
                    }
                    return Err(err).with_context(|| message);
                }
            }
        }

        bail!("Metis /quote 请求失败 url={url}")
    }

    /// /swap 请求
    #[allow(dead_code)]
    pub async fn swap(&self, req: &SwapRequest) -> Result<SwapResponse> {
        self.post_json("swap", req, swap_request_summary(req)).await
    }

    /// /swap-instructions 请求
    #[allow(dead_code)]
    pub async fn swap_instructions(
        &self,
        req: &SwapInstructionsRequest,
    ) -> Result<SwapInstructionsResponse> {
        self.post_json("swap-instructions", req, swap_request_summary(req))
            .await
    }

    /// 批量 /swap-instructions 请求（按输入顺序返回，任一失败则返回错误）
    #[allow(dead_code)]
    pub async fn swap_instructions_batch(
        &self,
        reqs: &[SwapInstructionsRequest],
    ) -> Result<Vec<SwapInstructionsResponse>> {
        let mut handles: Vec<tokio::task::JoinHandle<Result<SwapInstructionsResponse>>> =
            Vec::with_capacity(reqs.len());
        for req in reqs {
            let client = self.clone();
            let req = req.clone();
            handles.push(tokio::spawn(
                async move { client.swap_instructions(&req).await },
            ));
        }
        let mut out = Vec::with_capacity(handles.len());
        for handle in handles {
            let resp = handle.await??;
            out.push(resp);
        }
        Ok(out)
    }

    async fn post_json<Req, Resp>(&self, path: &str, req: &Req, summary: String) -> Result<Resp>
    where
        Req: Serialize + ?Sized,
        Resp: DeserializeOwned,
    {
        let url = self.endpoint(path);
        let attempts = metis_http_retries().saturating_add(1).max(1);

        for attempt in 1..=attempts {
            match self.http.post(&url).json(req).send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        return resp
                            .json::<Resp>()
                            .await
                            .with_context(|| format!("Metis /{path} 解析失败 request={summary}"));
                    }

                    let status = resp.status();
                    let body = response_body(resp).await;
                    let message = format!(
                        "Metis /{} 返回 {} attempt={}/{} request={} body={}",
                        path,
                        status,
                        attempt,
                        attempts,
                        summary,
                        truncate_body(&body)
                    );
                    if is_retryable_metis_status(status) && attempt < attempts {
                        warn!("{message}; retrying");
                        sleep(metis_retry_delay()).await;
                        continue;
                    }
                    bail!(message);
                }
                Err(err) => {
                    let message = format!(
                        "Metis /{} 请求失败 attempt={}/{} request={} error={}",
                        path, attempt, attempts, summary, err
                    );
                    if is_retryable_reqwest_error(&err) && attempt < attempts {
                        warn!("{message}; retrying");
                        sleep(metis_retry_delay()).await;
                        continue;
                    }
                    return Err(err).with_context(|| message);
                }
            }
        }

        bail!("Metis /{path} 请求失败 request={summary}")
    }
}

fn metis_http_retries() -> usize {
    std::env::var("METIS_HTTP_RETRIES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
}

fn metis_retry_delay() -> Duration {
    let ms = std::env::var("METIS_HTTP_RETRY_DELAY_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);
    Duration::from_millis(ms)
}

fn is_retryable_metis_status(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

fn is_retryable_reqwest_error(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect()
}

async fn response_body(resp: reqwest::Response) -> String {
    resp.text()
        .await
        .unwrap_or_else(|err| format!("<failed to read response body: {err}>"))
}

fn truncate_body(body: &str) -> String {
    let cleaned = body.replace(['\n', '\r'], " ");
    const LIMIT: usize = 512;
    let mut chars = cleaned.chars();
    let truncated: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

fn swap_request_summary(req: &SwapRequest) -> String {
    if let Some(quote) = req.quote_response.as_ref() {
        format!(
            "user={} input={} output={} in_amount={} out_amount={}",
            req.user_public_key,
            quote.input_mint,
            quote.output_mint,
            quote.in_amount,
            quote.out_amount
        )
    } else {
        format!("user={} quote_response=<none>", req.user_public_key)
    }
}

#[allow(dead_code)]
pub fn build_quote_example() -> QuoteResponse {
    use serde_json::{json, Value};

    let v: Value = json!({
        "inputMint": "So11111111111111111111111111111111111111112",
        "outputMint": "So11111111111111111111111111111111111111112",
        "inAmount": "233500000",
        "outAmount": "233514982",
        "otherAmountThreshold": "233514982",
        "swapMode": "ExactIn",
        "slippageBps": 0,
        "priceImpactPct": "0",
        "routePlan": [
            {
                "swapInfo": {
                    "ammKey": "51FQwjrvo8J8zXUaKyAznJ5NYpoiTCuqAqCu3HAMB9NZ",
                    "label": "BisonFi",
                    "inputMint": "So11111111111111111111111111111111111111112",
                    "outputMint": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                    "inAmount": "233500000",
                    "outAmount": "28874193",
                    "feeAmount": null,
                    "feeMint": null
                },
                "percent": 100,
                "bps": null
            },
            {
                "swapInfo": {
                    "ammKey": "6n9VhCwQ7EwK6NqFDjnHPzEk6wZdRBTfh43RFgHQWHuQ",
                    "label": "HumidiFi",
                    "inputMint": "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                    "outputMint": "So11111111111111111111111111111111111111112",
                    "inAmount": "28874193",
                    "outAmount": "233514982",
                    "feeAmount": null,
                    "feeMint": null
                },
                "percent": 100,
                "bps": null
            }
        ],
        "platformFee": null,
        "instructionVersion": null,
        "contextSlot": 396253969,
        "timeTaken": 0.000100088
    });

    serde_json::from_value::<QuoteResponse>(v).expect("Value -> QuoteResponse 反序列化失败")
}
