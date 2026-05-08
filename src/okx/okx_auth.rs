use anyhow::{Context, Result};
use base64::{engine::general_purpose, Engine as _};
use chrono::{SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use reqwest::RequestBuilder;
use sha2::Sha256;

use crate::state::{
    OKX_API_KEY as STATIC_OKX_API_KEY, OKX_PASSPHRASE as STATIC_OKX_PASSPHRASE,
    OKX_PROJECT_ID as STATIC_OKX_PROJECT_ID, OKX_SECRET_KEY as STATIC_OKX_SECRET_KEY,
};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct OkxAuth {
    api_key: String,
    secret_key: String,
    passphrase: String,
    project_id: String,
}

#[derive(Debug, Clone)]
pub struct OkxSignedHeaders {
    pub access_key: String,
    pub access_sign: String,
    pub access_timestamp: String,
    pub access_passphrase: String,
    pub access_project: String,
}

impl OkxAuth {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            api_key: load_credential("OKX_API_KEY", STATIC_OKX_API_KEY)
                .context("缺少 OKX_API_KEY（环境变量或 state.rs 常量）")?,
            secret_key: load_credential("OKX_SECRET_KEY", STATIC_OKX_SECRET_KEY)
                .context("缺少 OKX_SECRET_KEY（环境变量或 state.rs 常量）")?,
            passphrase: load_credential("OKX_PASSPHRASE", STATIC_OKX_PASSPHRASE)
                .context("缺少 OKX_PASSPHRASE（环境变量或 state.rs 常量）")?,
            project_id: load_credential("OKX_PROJECT_ID", STATIC_OKX_PROJECT_ID)
                .context("缺少 OKX_PROJECT_ID（环境变量或 state.rs 常量）")?,
        })
    }

    pub fn signed_headers(
        &self,
        method: &str,
        request_path: &str,
        body: &str,
    ) -> Result<OkxSignedHeaders> {
        let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        self.signed_headers_with_timestamp(method, request_path, body, timestamp)
    }

    pub fn signed_headers_with_timestamp(
        &self,
        method: &str,
        request_path: &str,
        body: &str,
        timestamp: String,
    ) -> Result<OkxSignedHeaders> {
        let prehash = format!(
            "{}{}{}{}",
            timestamp,
            method.to_uppercase(),
            request_path,
            body
        );

        let mut mac = HmacSha256::new_from_slice(self.secret_key.as_bytes())
            .context("初始化 OKX HMAC 失败")?;
        mac.update(prehash.as_bytes());
        let signature = general_purpose::STANDARD.encode(mac.finalize().into_bytes());

        Ok(OkxSignedHeaders {
            access_key: self.api_key.clone(),
            access_sign: signature,
            access_timestamp: timestamp,
            access_passphrase: self.passphrase.clone(),
            access_project: self.project_id.clone(),
        })
    }
}

fn load_credential(env_name: &str, fallback: &str) -> Result<String> {
    if let Ok(value) = std::env::var(env_name) {
        let trimmed = value.trim();
        if !trimmed.is_empty() && trimmed != "..." {
            return Ok(trimmed.to_string());
        }
    }

    let trimmed = fallback.trim();
    if !trimmed.is_empty() && trimmed != "..." {
        return Ok(trimmed.to_string());
    }

    anyhow::bail!("{env_name} 未配置")
}

impl OkxSignedHeaders {
    pub fn apply(self, builder: RequestBuilder) -> RequestBuilder {
        builder
            .header("OK-ACCESS-KEY", self.access_key)
            .header("OK-ACCESS-SIGN", self.access_sign)
            .header("OK-ACCESS-TIMESTAMP", self.access_timestamp)
            .header("OK-ACCESS-PASSPHRASE", self.access_passphrase)
            .header("OK-ACCESS-PROJECT", self.access_project)
            .header("Content-Type", "application/json")
    }
}

#[cfg(test)]
mod tests {
    use super::OkxAuth;

    #[test]
    fn signs_stable_payload() {
        let auth = OkxAuth {
            api_key: "key".to_string(),
            secret_key: "secret".to_string(),
            passphrase: "pass".to_string(),
            project_id: "project".to_string(),
        };

        let headers = auth
            .signed_headers_with_timestamp(
                "GET",
                "/api/v6/dex/aggregator/quote?chainIndex=501&amount=100",
                "",
                "2024-01-02T03:04:05.678Z".to_string(),
            )
            .expect("signature generation should succeed");

        assert_eq!(
            headers.access_sign,
            "9jsriDbNfzOw7ocJBtlaxTEzZRnx/eMUult5OZC52ng="
        );
    }
}
