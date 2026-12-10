use crate::kalshi::auth::Signer;
use crate::kalshi::types::*;
use anyhow::{anyhow, Result};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::time::Duration;

#[derive(Clone)]
pub struct Client {
    pub base_url: String,
    pub signer: Option<Signer>,
    http: reqwest::Client,
}

impl Client {
    pub fn new(base_url: impl Into<String>, signer: Option<Signer>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let http = reqwest::Client::builder()
            .pool_max_idle_per_host(8)
            .tcp_keepalive(Duration::from_secs(30))
            .timeout(Duration::from_secs(8))
            .user_agent("KalshiAIScalper/3.0.0")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url,
            signer,
            http,
        }
    }

    fn path_prefix(&self) -> &str {
        if let Some(idx) = self.base_url.find("://") {
            let rest = &self.base_url[idx + 3..];
            if let Some(slash) = rest.find('/') {
                return &rest[slash..];
            }
        }
        ""
    }

    async fn request<T: DeserializeOwned, B: serde::Serialize>(
        &self,
        method: Method,
        endpoint: &str,
        body: Option<&B>,
        auth_required: bool,
    ) -> Result<T> {
        let url = format!("{}{}", self.base_url, endpoint);
        let mut req = self.http.request(method.clone(), &url);
        req = req.header("Accept", "application/json");

        if let Some(b) = body {
            req = req.json(b);
        }

        if auth_required {
            let signer = self
                .signer
                .as_ref()
                .ok_or_else(|| anyhow!("Kalshi API credentials not configured"))?;
            let full_path = format!("{}{}", self.path_prefix(), endpoint);
            let (key_id, ts, sig) = signer.auth_headers(method.as_str(), &full_path)?;
            req = req
                .header("KALSHI-ACCESS-KEY", key_id)
                .header("KALSHI-ACCESS-TIMESTAMP", ts)
                .header("KALSHI-ACCESS-SIGNATURE", sig);
        }

        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            if let Ok(err_obj) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(err) = err_obj.get("error") {
                    let code = err.get("code").and_then(|v| v.as_str()).unwrap_or("");
                    let msg = err.get("message").and_then(|v| v.as_str()).unwrap_or(&text);
                    return Err(anyhow!("kalshi perps api {}: {}", code, msg));
                }
            }
            return Err(anyhow!("kalshi perps HTTP {}: {}", status.as_u16(), text));
        }

        if text.trim().is_empty() {
            return serde_json::from_str("null").map_err(Into::into);
        }
        serde_json::from_str(&text).map_err(|e| anyhow!("decode {} failed: {}", endpoint, e))
    }

    pub async fn get_perp_markets(&self, limit: usize) -> Result<Vec<PerpMarket>> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            markets: Vec<PerpMarket>,
        }
        let ep = format!("/margin/markets?limit={}", limit.clamp(1, 500));
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, false).await?;
        Ok(r.markets)
    }

    pub async fn get_perp_market(&self, ticker: &str) -> Result<PerpMarket> {
        #[derive(Deserialize)]
        struct Resp {
            market: PerpMarket,
        }
        let ep = format!("/margin/markets/{}", ticker.trim().to_uppercase());
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, false).await?;
        Ok(r.market)
    }

    pub async fn get_perp_orderbook(&self, ticker: &str, depth: usize) -> Result<Orderbook> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            orderbook: RawOrderbookPayload,
        }
        let t = ticker.trim().to_uppercase();
        let ep = format!("/margin/markets/{}/orderbook?depth={}", t, depth.clamp(1, 50));
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, false).await?;
        Ok(normalize_perp_orderbook(&t, &r.orderbook))
    }

    pub async fn get_perp_trades(&self, ticker: &str, limit: usize) -> Result<Vec<PerpTrade>> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            trades: Vec<PerpTrade>,
        }
        let t = ticker.trim().to_uppercase();
        let ep = format!("/margin/trades?ticker={}&limit={}", t, limit.clamp(1, 100));
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, false).await?;
        Ok(r.trades)
    }

    pub async fn get_margin_balance(&self, compute_avail: bool) -> Result<MarginBalanceResponse> {
        let ep = format!(
            "/margin/balance?compute_available_balance={}",
            compute_avail
        );
        self.request(Method::GET, &ep, None::<&()>, true).await
    }

    pub async fn get_margin_positions(&self, ticker: &str) -> Result<Vec<MarginPosition>> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            positions: Vec<MarginPosition>,
        }
        let ep = if ticker.trim().is_empty() {
            "/margin/positions".to_string()
        } else {
            format!("/margin/positions?ticker={}", ticker.trim().to_uppercase())
        };
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, true).await?;
        Ok(r.positions)
    }

    pub async fn get_margin_fee_tiers(&self) -> Result<MarginFeeTiersResponse> {
        self.request(Method::GET, "/margin/fee_tiers", None::<&()>, true)
            .await
    }

    pub async fn create_margin_order(
        &self,
        order: &CreateMarginOrderRequest,
    ) -> Result<MarginOrderResponse> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            order: Option<MarginOrderResponse>,
            #[serde(flatten)]
            flat: MarginOrderResponse,
        }
        let r: Resp = self
            .request(Method::POST, "/margin/orders", Some(order), true)
            .await?;
        if let Some(o) = r.order {
            if !o.order_id.is_empty() {
                return Ok(o);
            }
        }
        Ok(r.flat)
    }

    pub async fn cancel_margin_order(&self, order_id: &str) -> Result<()> {
        let ep = format!("/margin/orders/{}", order_id);
        let _: serde_json::Value = self
            .request(Method::DELETE, &ep, None::<&()>, true)
            .await
            .unwrap_or(serde_json::Value::Null);
        Ok(())
    }

    pub async fn cancel_all_margin_orders(&self) -> Result<()> {
        let _: serde_json::Value = self
            .request(Method::DELETE, "/margin/orders", None::<&()>, true)
            .await
            .unwrap_or(serde_json::Value::Null);
        Ok(())
    }

    pub async fn get_margin_fills(&self, ticker: &str, limit: usize) -> Result<Vec<MarginFill>> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            fills: Vec<MarginFill>,
        }
        let ep = format!(
            "/margin/fills?ticker={}&limit={}",
            ticker.trim().to_uppercase(),
            limit.clamp(1, 100)
        );
        let r: Resp = self.request(Method::GET, &ep, None::<&()>, true).await?;
        Ok(r.fills)
    }
}
