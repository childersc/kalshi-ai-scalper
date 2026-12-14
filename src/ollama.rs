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
#[allow(dead_code)]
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
    pub macro_trend: String,
    pub macro_trend_bps: f64,
    pub allowed_bias: String,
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
            "PERP:{} bid={:.4} ask={:.4} sp={:.1}bps | MACRO_TREND:{}({:+.1}bps) | BIAS:{}\n\
             OBI={:+.2} tape={:+.2} ema={:+.1}bps rsi={:.0} quant={}({:+.2}) | {}\n\
             Reply with JSON ONLY: {{\"action\":\"<LONG or SHORT or HOLD or EXIT>\",\"confidence\":0.75,\"entry_style\":\"MAKER\",\"target_price\":{:.4},\"take_profit_bps\":{:.0},\"stop_loss_bps\":{:.0},\"reasoning\":\"5 words\"}}",
            p.ticker, p.best_bid, p.best_ask, p.spread_bps, p.macro_trend, p.macro_trend_bps, p.allowed_bias,
            p.obi, p.tape_delta, p.ema_diff_bps, p.rsi14,
            p.quant_suggestion, p.quant_score, pos_line,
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
                    "content": "You are a Kalshi Perps scalper. Output ONLY one JSON object.\n\
                                Rules:\n\
                                1) RESPECT MACRO_TREND and BIAS: NEVER output LONG if MACRO_TREND is BEAR or BIAS is Short Only. NEVER output SHORT if MACRO_TREND is BULL or BIAS is Long Only.\n\
                                2) If OBI > +0.15 and tape > +0.10 (and LONG is allowed): action=\"LONG\", confidence=0.72..0.90.\n\
                                3) If OBI < -0.15 and tape < -0.10 (and SHORT is allowed): action=\"SHORT\", confidence=0.72..0.90.\n\
                                4) Otherwise: action=\"HOLD\", confidence=0.35..0.50.\n\
                                5) If POS is open and flow reversed strongly against POS: action=\"EXIT\", confidence=0.75."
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

    /// Asks local Ollama to analyze recent closed-trade performance and return a safe JSON tuning patch.
    pub async fn suggest_tuning_patch(&self, model: &str, report: &str) -> Result<AutoTuneSuggestion> {
        let url = format!("{}/api/chat", self.base_url);
        let sys = "You are a quantitative scalping optimizer for Kalshi Perpetuals. \
            Analyze the user's recent closed trades, fees, exit reasons, Avg Peak (MFE), Avg Loser Peak, and volatility, then output ONLY a single raw JSON object with improved tuning parameters and a short `reason` string. \
            Allowed numeric/bool keys: take_profit_bps (20..60), stop_loss_bps (14..50), trailing_stop_bps (0..25), max_hold_seconds (180..1800), signal_threshold (0.15..0.45), min_ai_confidence (0.50..0.80), cooldown_seconds (5..60), prefer_maker_orders (bool), reason (string). \
            Rules: NEVER set take_profit_bps below 20 bps (minimum fee-clearing profit floor so every TP hit is net-positive after fees even on a Taker exit!). Use Avg Peak (MFE) and Avg Loser Peak to calibrate take_profit_bps — if losing trades are peaking at +22..+40 bps before reversing, lower take_profit_bps to ~85% of Avg Peak (strict minimum 20 bps) so they bank positive net wins before reversing! If most exits are Max-Hold Taker timeouts, keep prefer_maker_orders=true. If most exits are Stop-Loss noise hits, widen stop_loss_bps. If volatility is <1.5bps, raise signal_threshold. Output ONLY valid JSON, no markdown.";

        let mut body = serde_json::json!({
            "model": model,
            "stream": false,
            "messages": [
                {"role": "system", "content": sys},
                {"role": "user", "content": report}
            ],
            "options": {
                "temperature": 0.15,
                "num_ctx": 1536,
                "num_predict": 220
            }
        });
        let ml = model.to_lowercase();
        if ml.contains("qwen3") || ml.contains("deepseek-r1") || ml.contains("gemma4") || ml.contains("thinking") {
            body["think"] = serde_json::json!(false);
        }

        let resp = self.http.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("ollama auto-tune HTTP {}: {}", status, text));
        }
        let v: serde_json::Value = resp.json().await?;
        let raw = v
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .trim();

        // Extract JSON object between first '{' and last '}'
        let start = raw.find('{').ok_or_else(|| anyhow!("AI auto-tuner returned no JSON object"))?;
        let end = raw.rfind('}').ok_or_else(|| anyhow!("AI auto-tuner returned incomplete JSON"))?;
        let slice = &raw[start..=end];
        let parsed: serde_json::Value = serde_json::from_str(slice)
            .map_err(|e| anyhow!("AI auto-tuner JSON parse error: {}", e))?;

        let reason = parsed
            .get("reason")
            .and_then(|r| r.as_str())
            .unwrap_or("Adjusted parameters based on recent trade telemetry")
            .to_string();

        // Build strictly whitelisted & clamped patch map
        let mut safe_patch = serde_json::Map::new();
        if let Some(x) = parsed.get("take_profit_bps").and_then(|v| v.as_f64()) {
            safe_patch.insert("take_profit_bps".into(), serde_json::json!(x.clamp(20.0, 60.0)));
        }
        if let Some(x) = parsed.get("stop_loss_bps").and_then(|v| v.as_f64()) {
            safe_patch.insert("stop_loss_bps".into(), serde_json::json!(x.clamp(14.0, 50.0)));
        }
        if let Some(x) = parsed.get("trailing_stop_bps").and_then(|v| v.as_f64()) {
            safe_patch.insert("trailing_stop_bps".into(), serde_json::json!(x.clamp(0.0, 25.0)));
        }
        if let Some(x) = parsed.get("max_hold_seconds").and_then(|v| v.as_u64()) {
            safe_patch.insert("max_hold_seconds".into(), serde_json::json!(x.clamp(180, 1800)));
        }
        if let Some(x) = parsed.get("signal_threshold").and_then(|v| v.as_f64()) {
            safe_patch.insert("signal_threshold".into(), serde_json::json!(x.clamp(0.15, 0.45)));
        }
        if let Some(x) = parsed.get("min_ai_confidence").and_then(|v| v.as_f64()) {
            safe_patch.insert("min_ai_confidence".into(), serde_json::json!(x.clamp(0.50, 0.80)));
        }
        if let Some(x) = parsed.get("cooldown_seconds").and_then(|v| v.as_u64()) {
            safe_patch.insert("cooldown_seconds".into(), serde_json::json!(x.clamp(5, 60)));
        }
        if let Some(b) = parsed.get("prefer_maker_orders").and_then(|v| v.as_bool()) {
            safe_patch.insert("prefer_maker_orders".into(), serde_json::json!(b));
        }

        if safe_patch.is_empty() {
            return Err(anyhow!("AI auto-tuner suggested no valid parameter changes"));
        }

        let patch_json = serde_json::to_string(&serde_json::Value::Object(safe_patch))?;
        Ok(AutoTuneSuggestion { patch_json, reason })
    }
}

#[derive(Debug, Clone)]
pub struct AutoTuneSuggestion {
    pub patch_json: String,
    pub reason: String,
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
