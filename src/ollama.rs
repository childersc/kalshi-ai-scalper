use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Decision {
    pub action: String, // LONG, SHORT, HOLD, EXIT
    pub confidence: f64,
    pub entry_style: String, // TAKER, MAKER
    pub target_price: f64,
    pub take_profit_bps: f64,
    pub stop_loss_bps: f64,
    pub reasoning: String,
    pub model: String,
    pub latency_ms: u64,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct PromptContext {
    pub ticker: String,
    pub asset_class: String,
    pub leverage: f64,
    pub best_bid: f64,
    pub best_ask: f64,
    pub mid_price: f64,
    pub basis_bps: f64,
    pub spread_bps: f64,
    pub obi: f64,
    pub tape_delta: f64,
    pub ema_diff_bps: f64,
    pub rsi14: f64,
    pub z_score: f64,
    pub taker_rt_fee_bps: f64,
    pub quant_suggestion: String,
    pub quant_score: f64,
    pub available_cash_usd: f64,
    pub max_margin_usd: f64,
    pub default_tp_bps: f64,
    pub default_sl_bps: f64,
    pub has_position: bool,
    pub position_side: String,
    pub position_qty: f64,
    pub position_pnl_bps: f64,
    pub position_hold_sec: f64,
}

#[derive(Clone)]
pub struct Client {
    pub base_url: String,
    pub timeout_sec: u64,
    http: reqwest::Client,
}

impl Client {
    pub fn new(base_url: impl Into<String>, timeout_sec: u64) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        let timeout_sec = timeout_sec.max(30);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_sec))
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(4)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url,
            timeout_sec,
            http,
        }
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        #[derive(Deserialize)]
        struct TagsResp {
            #[serde(default)]
            models: Vec<ModelInfo>,
        }
        let url = format!("{}/api/tags", self.base_url);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    anyhow!("cannot connect to Ollama at {} (is Ollama running?)", self.base_url)
                } else if e.is_timeout() {
                    anyhow!("Ollama /api/tags timed out")
                } else {
                    anyhow!("{:#}", e)
                }
            })?;
        if !resp.status().is_success() {
            return Err(anyhow!("ollama /api/tags HTTP {}", resp.status().as_u16()));
        }
        let parsed: TagsResp = resp.json().await?;
        Ok(parsed.models)
    }

    pub async fn decide_scalp(
        &self,
        model: &str,
        temperature: f64,
        p: &PromptContext,
    ) -> Result<Decision> {
        let start = Instant::now();
        let pos_line = if p.has_position {
            format!(
                "POS:{} {:.2} pnl={:+.1}bps hold={:.0}s",
                p.position_side, p.position_qty, p.position_pnl_bps, p.position_hold_sec
            )
        } else {
            format!(
                "POS:FLAT cash=${:.2} maxM=${:.2}",
                p.available_cash_usd, p.max_margin_usd
            )
        };

        let user_prompt = format!(
            "PERP:{}({}) {:.1}x bid={:.4} ask={:.4} sp={:.1}bps basis={:+.1}bps\n\
             SIG:OBI={:+.2} tape={:+.2} ema={:+.1}bps rsi={:.0} z={:+.2} rtFee={:.0}bps\n\
             QUANT:{}({:+.2}) TP={:.0} SL={:.0} | {}\n\
             Return JSON ONLY: {{\"action\":\"HOLD|SHORT|LONG|EXIT\",\"confidence\":0.0-1.0,\"entry_style\":\"MAKER|TAKER\",\"target_price\":{:.4},\"take_profit_bps\":{:.0},\"stop_loss_bps\":{:.0},\"reasoning\":\"<=10 words\"}}",
            p.ticker, p.asset_class, p.leverage, p.best_bid, p.best_ask, p.spread_bps, p.basis_bps,
            p.obi, p.tape_delta, p.ema_diff_bps, p.rsi14, p.z_score, p.taker_rt_fee_bps,
            p.quant_suggestion, p.quant_score, p.default_tp_bps, p.default_sl_bps, pos_line,
            p.mid_price, p.default_tp_bps, p.default_sl_bps
        );

        let lower_model = model.to_lowercase();
        let is_thinking_family = lower_model.contains("qwen3")
            || lower_model.contains("deepseek")
            || lower_model.contains("qwq")
            || lower_model.contains("gemma4")
            || lower_model.contains("r1");

        // Do NOT force `format: "json"` (known to stall llama.cpp GBNF grammar on some Ollama builds).
        // Our parse_decision_json() cleanly extracts the JSON object directly from normal completion text.
        let mut body = serde_json::json!({
            "model": model,
            "stream": false,
            "keep_alive": "10m",
            "options": {
                "temperature": temperature,
                "num_ctx": 1024,
                "num_predict": 96
            },
            "messages": [
                {
                    "role": "system",
                    "content": "Unbiased Kalshi Perps scalper. Reply with ONLY one compact JSON object. Default to HOLD when signals conflict. Call SHORT when OBI/tape/EMA are negative; call LONG only when positive; call EXIT if an open trade reverses."
                },
                {
                    "role": "user",
                    "content": user_prompt
                }
            ]
        });
        if is_thinking_family {
            body["think"] = serde_json::Value::Bool(false);
        }

        let url = format!("{}/api/chat", self.base_url);
        let resp = match self.http.post(&url).json(&body).send().await {
            Ok(r) => r,
            Err(e) => {
                if e.is_timeout() {
                    let ps_hint = self.running_models_hint().await;
                    return Err(anyhow!(
                        "timed out after {}s waiting for '{}'{} — try restarting Ollama from the Windows system tray (Quit & reopen), or use Quant Only",
                        self.timeout_sec,
                        model,
                        ps_hint
                    ));
                } else if e.is_connect() {
                    return Err(anyhow!(
                        "connection refused at {} (is Ollama running?)",
                        self.base_url
                    ));
                } else {
                    return Err(anyhow!("request error: {:#}", e));
                }
            }
        };
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("ollama HTTP {}: {}", status, text));
        }

        #[derive(Default, Deserialize)]
        struct ChatMsg {
            #[serde(default)]
            content: String,
        }
        #[derive(Deserialize)]
        struct ChatResp {
            #[serde(default)]
            message: ChatMsg,
        }
        let parsed_resp: ChatResp = resp.json().await?;
        let mut dec = parse_decision_json(&parsed_resp.message.content)?;
        dec.model = model.to_string();
        dec.latency_ms = start.elapsed().as_millis() as u64;
        dec.timestamp = Utc::now();
        Ok(dec)
    }

    async fn running_models_hint(&self) -> String {
        let url = format!("{}/api/ps", self.base_url);
        let Ok(resp) = self.http.get(&url).timeout(Duration::from_secs(2)).send().await else {
            return String::new();
        };
        let Ok(v) = resp.json::<serde_json::Value>().await else {
            return String::new();
        };
        let Some(arr) = v.get("models").and_then(|m| m.as_array()) else {
            return String::new();
        };
        if arr.is_empty() {
            return " (Ollama /api/ps shows 0 models loaded — runner may be wedged)".into();
        }
        let names: Vec<String> = arr
            .iter()
            .filter_map(|m| {
                let n = m.get("name").and_then(|x| x.as_str())?;
                let sz = m.get("size").and_then(|x| x.as_u64()).unwrap_or(0) as f64 / 1_073_741_824.0;
                let vram = m.get("size_vram").and_then(|x| x.as_u64()).unwrap_or(0) as f64 / 1_073_741_824.0;
                Some(format!("{} ({:.1}GB VRAM/{:.1}GB)", n, vram, sz))
            })
            .collect();
        if names.is_empty() {
            String::new()
        } else {
            format!(" [loaded: {}]", names.join(", "))
        }
    }

    pub async fn pull_model(&self, model: &str) -> Result<()> {
        let url = format!("{}/api/pull", self.base_url);
        let body = serde_json::json!({
            "name": model,
            "stream": false
        });
        let resp = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()?
            .post(&url)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("ollama pull HTTP {}: {}", status, text));
        }
        Ok(())
    }
}

pub fn pick_best_model(models: &[ModelInfo]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    // Sort candidates by smallest size (fastest inference for live scalping!)
    let mut sorted = models.to_vec();
    sorted.sort_by_key(|m| if m.size == 0 { u64::MAX } else { m.size });

    // 1. Prefer smallest non-vision, non-embed chat model first
    for m in &sorted {
        let lower = m.name.to_lowercase();
        if !lower.contains("embed")
            && !lower.contains("nomic")
            && !lower.contains("-vl")
            && !lower.contains("vl:")
            && !lower.contains("vision")
            && !lower.contains("llava")
            && !lower.contains("bakllava")
        {
            return Some(m.name.clone());
        }
    }
    // 2. Fallback to smallest non-embed model
    for m in &sorted {
        let lower = m.name.to_lowercase();
        if !lower.contains("embed") && !lower.contains("nomic") {
            return Some(m.name.clone());
        }
    }
    Some(sorted[0].name.clone())
}

pub fn is_slow_vision_model(name: &str) -> bool {
    let l = name.to_lowercase();
    l.contains("-vl") || l.contains("vl:") || l.contains("vision") || l.contains("llava")
}

pub fn parse_decision_json(raw: &str) -> Result<Decision> {
    let mut cleaned = raw.trim().to_string();
    // Strip <think>...</think> blocks if any reasoning model outputs them
    while let Some(s) = cleaned.find("<think>") {
        if let Some(e) = cleaned[s..].find("</think>") {
            cleaned.replace_range(s..s + e + 8, "");
        } else {
            cleaned.truncate(s);
            break;
        }
    }
    let start = cleaned
        .find('{')
        .ok_or_else(|| anyhow!("no JSON object in Ollama output"))?;
    let end = cleaned
        .rfind('}')
        .ok_or_else(|| anyhow!("unclosed JSON object in Ollama output"))?;
    let slice = &cleaned[start..=end];

    let v: serde_json::Value = serde_json::from_str(slice)?;
    let raw_action = v
        .get("action")
        .and_then(|x| x.as_str())
        .unwrap_or("HOLD")
        .trim()
        .to_uppercase();
    let action = match raw_action.as_str() {
        "LONG" | "BUY" | "BUY_YES" => "LONG",
        "SHORT" | "SELL" | "BUY_NO" => "SHORT",
        "EXIT" | "CLOSE" | "FLATTEN" => "EXIT",
        _ => "HOLD",
    }
    .to_string();

    let mut conf = v.get("confidence").and_then(|x| x.as_f64()).unwrap_or(0.0);
    if conf > 1.0 && conf <= 100.0 {
        conf /= 100.0;
    }
    conf = conf.clamp(0.0, 1.0);

    let style = match v
        .get("entry_style")
        .and_then(|x| x.as_str())
        .unwrap_or("TAKER")
        .trim()
        .to_uppercase()
        .as_str()
    {
        "MAKER" => "MAKER",
        _ => "TAKER",
    }
    .to_string();

    Ok(Decision {
        action,
        confidence: conf,
        entry_style: style,
        target_price: v.get("target_price").and_then(|x| x.as_f64()).unwrap_or(0.0),
        take_profit_bps: v
            .get("take_profit_bps")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0),
        stop_loss_bps: v
            .get("stop_loss_bps")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.0),
        reasoning: v
            .get("reasoning")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        model: String::new(),
        latency_ms: 0,
        timestamp: Utc::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_decision_variants_and_strips_think() {
        let raw = "<think>analyzing orderbook...</think>\n```json\n{\"action\":\"long\",\"confidence\":82,\"entry_style\":\"taker\",\"reasoning\":\"Strong OBI\"}\n```";
        let d = parse_decision_json(raw).unwrap();
        assert_eq!(d.action, "LONG");
        assert!((d.confidence - 0.82).abs() < 1e-6);
        assert_eq!(d.entry_style, "TAKER");
        assert_eq!(d.reasoning, "Strong OBI");
    }

    #[test]
    fn picks_fast_non_vision_model_first() {
        let models = vec![
            ModelInfo { name: "qwen3-vl:8b".into(), size: 5_000_000_000 },
            ModelInfo { name: "qwen2.5:3b".into(), size: 2_000_000_000 },
        ];
        assert_eq!(pick_best_model(&models).as_deref(), Some("qwen2.5:3b"));
    }
}
