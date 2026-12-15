use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TradingMode {
    Paper,
    Demo,
    Live,
}

impl Default for TradingMode {
    fn default() -> Self {
        Self::Paper
    }
}

impl TradingMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Paper => "PAPER",
            Self::Demo => "DEMO",
            Self::Live => "LIVE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrategyMode {
    #[serde(rename = "HYBRID_AI")]
    HybridAI,
    #[serde(rename = "QUANT_ONLY")]
    QuantOnly,
    #[serde(rename = "AI_AUTONOMOUS")]
    AIAutonomous,
}

impl Default for StrategyMode {
    fn default() -> Self {
        Self::HybridAI
    }
}

impl StrategyMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::HybridAI => "Hybrid (Instant AI Bias)",
            Self::QuantOnly => "Quant Only (0ms AI)",
            Self::AIAutonomous => "AI Autonomous",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DirectionBias {
    #[serde(rename = "AUTO_TREND")]
    AutoTrend,
    #[serde(rename = "BOTH")]
    Both,
    #[serde(rename = "LONG_ONLY")]
    LongOnly,
    #[serde(rename = "SHORT_ONLY")]
    ShortOnly,
}

impl Default for DirectionBias {
    fn default() -> Self {
        Self::AutoTrend
    }
}

impl DirectionBias {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::AutoTrend => "Auto Trend",
            Self::Both => "Both",
            Self::LongOnly => "Long Only",
            Self::ShortOnly => "Short Only",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: TradingMode,
    pub kalshi_api_key_id: String,
    pub kalshi_private_key_path: String,
    pub kalshi_private_key_pem: String,
    pub kalshi_prod_base_url: String,
    pub kalshi_demo_base_url: String,
    pub use_subaccount: i32,

    // Local Ollama AI settings
    pub ollama_url: String,
    pub ollama_model: String,
    pub ollama_timeout_sec: u64,
    pub ollama_temperature: f64,
    pub ai_call_interval_sec: u64,
    pub min_ai_confidence: f64,

    // Active Kalshi Perp Instrument
    pub active_ticker: String,
    pub poll_interval_ms: u64,

    // Perps Scalping Strategy Parameters (bps)
    pub strategy_mode: StrategyMode,
    pub direction_bias: DirectionBias,
    pub signal_threshold: f64,
    pub prefer_maker_orders: bool,
    pub maker_order_ttl_sec: u64,
    pub take_profit_bps: f64,
    pub stop_loss_bps: f64,
    pub trailing_stop_bps: f64,
    pub max_hold_seconds: u64,
    pub min_net_edge_bps: f64,
    pub max_spread_bps: f64,
    pub cooldown_seconds: u64,
    pub default_maker_fee_bps: f64,
    pub default_taker_fee_bps: f64,

    // $12 Micro-Bankroll Margin Risk Guardrails
    pub starting_bankroll_usd: f64,
    pub equity_pct_per_trade: f64,
    pub max_margin_per_trade_usd: f64,
    pub max_total_margin_usd: f64,
    pub max_leverage: f64,
    pub max_daily_loss_usd: f64,
    pub max_consecutive_losses: usize,

    // Neural AI Voice Alerts (Kokoro-82M Offline / Online Fallback)
    pub voice_enabled: bool,
    pub voice_engine: String, // "kokoro" or "online"
    pub voice_name: String,
    pub voice_volume: f32,

    // Persist running state across app updates / restarts
    pub auto_resume_bot: bool,

    // Multi-instrument Watchlist & Concurrent Scanner
    pub watchlist: Vec<String>,
    pub enabled_instruments: Vec<String>,

    // Autonomous AI Self-Tuning Optimizer
    pub ai_auto_tune_enabled: bool,
    pub ai_auto_tune_every_n_trades: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: TradingMode::Paper,
            kalshi_api_key_id: String::new(),
            kalshi_private_key_path: String::new(),
            kalshi_private_key_pem: String::new(),
            kalshi_prod_base_url: "https://external-api.kalshi.com/trade-api/v2".to_string(),
            kalshi_demo_base_url: "https://external-api.demo.kalshi.co/trade-api/v2".to_string(),
            use_subaccount: 0,

            ollama_url: "http://127.0.0.1:11434".to_string(),
            ollama_model: "qwen2.5:3b".to_string(),
            ollama_timeout_sec: 60,
            ollama_temperature: 0.1,
            ai_call_interval_sec: 5,
            min_ai_confidence: 0.52,

            active_ticker: "KXBTCPERP".to_string(),
            poll_interval_ms: 300,

            strategy_mode: StrategyMode::HybridAI,
            direction_bias: DirectionBias::AutoTrend,
            signal_threshold: 0.20,
            prefer_maker_orders: true,
            maker_order_ttl_sec: 12,
            take_profit_bps: 35.0,
            stop_loss_bps: 45.0,
            trailing_stop_bps: 18.0,
            max_hold_seconds: 0,
            min_net_edge_bps: 8.0,
            max_spread_bps: 10.0,
            cooldown_seconds: 6,
            default_maker_fee_bps: 2.0,
            default_taker_fee_bps: 12.0,

            starting_bankroll_usd: 12.0,
            equity_pct_per_trade: 50.0,
            max_margin_per_trade_usd: 3.0,
            max_total_margin_usd: 8.0,
            max_leverage: 3.0,
            max_daily_loss_usd: 2.5,
            max_consecutive_losses: 0,

            voice_enabled: true,
            voice_engine: "kokoro".to_string(),
            voice_name: "af_heart".to_string(),
            voice_volume: 0.90,

            auto_resume_bot: false,

            watchlist: vec!["KXBTCPERP".to_string(), "KXETHPERP".to_string()],
            enabled_instruments: vec!["KXBTCPERP".to_string()],

            ai_auto_tune_enabled: true,
            ai_auto_tune_every_n_trades: 5,
        }
    }
}

impl Config {
    pub fn sanitize(&mut self) {
        if self.kalshi_prod_base_url.trim().is_empty() {
            self.kalshi_prod_base_url = "https://external-api.kalshi.com/trade-api/v2".to_string();
        }
        if self.kalshi_demo_base_url.trim().is_empty() {
            self.kalshi_demo_base_url =
                "https://external-api.demo.kalshi.co/trade-api/v2".to_string();
        }
        if self.ollama_url.trim().is_empty() {
            self.ollama_url = "http://127.0.0.1:11434".to_string();
        }
        if self.ollama_timeout_sec < 30 {
            self.ollama_timeout_sec = 60;
        }
        if self.ai_call_interval_sec < 2 {
            self.ai_call_interval_sec = 2;
        }
        if self.poll_interval_ms < 200 {
            self.poll_interval_ms = 200;
        }
        self.active_ticker = self.active_ticker.trim().to_uppercase();
        if self.active_ticker.is_empty() || !self.active_ticker.contains("PERP") {
            self.active_ticker = "KXBTCPERP".to_string();
        }
        if self.starting_bankroll_usd <= 0.0 {
            self.starting_bankroll_usd = 12.0;
        }
        self.equity_pct_per_trade = self.equity_pct_per_trade.clamp(1.0, 100.0);
        if self.max_margin_per_trade_usd <= 0.0 {
            self.max_margin_per_trade_usd = 3.0;
        }
        if self.max_total_margin_usd <= 0.0 {
            self.max_total_margin_usd = 8.0;
        }
        self.max_leverage = self.max_leverage.clamp(1.0, 20.0);
        if self.max_daily_loss_usd <= 0.0 {
            self.max_daily_loss_usd = 2.5;
        }
        // Always enforce fee-clearing positive-PnL Take-Profit floor on load/save
        let min_fee_positive_tp =
            (self.default_taker_fee_bps + self.default_maker_fee_bps + 6.0).max(20.0);
        if self.take_profit_bps < min_fee_positive_tp {
            self.take_profit_bps = min_fee_positive_tp;
        }
        if self.take_profit_bps < 2.0 {
            self.take_profit_bps = 35.0;
        }
        if self.stop_loss_bps < 2.0 {
            self.stop_loss_bps = 28.0;
        }
        if self.trailing_stop_bps < 0.0 {
            self.trailing_stop_bps = 0.0;
        }
        if self.max_spread_bps < 1.0 {
            self.max_spread_bps = 10.0;
        }
        if self.cooldown_seconds < 1 {
            self.cooldown_seconds = 1;
        }
        if self.max_hold_seconds > 0 && self.max_hold_seconds < 5 {
            self.max_hold_seconds = 15;
        }
        if self.default_maker_fee_bps < 0.0 {
            self.default_maker_fee_bps = 2.0;
        }
        if self.default_taker_fee_bps <= 0.0 {
            self.default_taker_fee_bps = 12.0;
        }
        if !(0.1..=1.0).contains(&self.min_ai_confidence) {
            self.min_ai_confidence = 0.55;
        }
        if !(0.05..=0.80).contains(&self.signal_threshold) {
            self.signal_threshold = 0.20;
        }
        if self.maker_order_ttl_sec < 2 {
            self.maker_order_ttl_sec = 12;
        }
        if self.voice_name.trim().is_empty() {
            self.voice_name = "af_heart".to_string();
        }
        self.voice_volume = self.voice_volume.clamp(0.1, 1.5);

        // Normalize watchlist & enabled_instruments
        let mut wl: Vec<String> = Vec::new();
        for t in &self.watchlist {
            let u = t.trim().to_uppercase();
            if !u.is_empty() && !wl.contains(&u) {
                wl.push(u);
            }
        }
        if wl.is_empty() {
            wl.push(self.active_ticker.clone());
        }
        self.watchlist = wl;

        let mut en: Vec<String> = Vec::new();
        for t in &self.enabled_instruments {
            let u = t.trim().to_uppercase();
            if !u.is_empty() && self.watchlist.contains(&u) && !en.contains(&u) {
                en.push(u);
            }
        }
        self.enabled_instruments = en;
    }

    pub fn is_starred(&self, ticker: &str) -> bool {
        let u = ticker.trim().to_uppercase();
        self.watchlist.iter().any(|t| t == &u)
    }

    pub fn is_instrument_enabled(&self, ticker: &str) -> bool {
        let u = ticker.trim().to_uppercase();
        self.enabled_instruments.iter().any(|t| t == &u)
    }

    pub fn toggle_star(&mut self, ticker: &str) {
        let u = ticker.trim().to_uppercase();
        if u.is_empty() {
            return;
        }
        if let Some(pos) = self.watchlist.iter().position(|t| t == &u) {
            self.watchlist.remove(pos);
            self.enabled_instruments.retain(|t| t != &u);
        } else {
            self.watchlist.push(u);
        }
    }

    pub fn toggle_instrument_enabled(&mut self, ticker: &str) {
        let u = ticker.trim().to_uppercase();
        if u.is_empty() {
            return;
        }
        if !self.watchlist.contains(&u) {
            self.watchlist.push(u.clone());
        }
        if let Some(pos) = self.enabled_instruments.iter().position(|t| t == &u) {
            self.enabled_instruments.remove(pos);
        } else {
            self.enabled_instruments.push(u);
        }
    }

    pub fn effective_base_url(&self) -> &str {
        match self.mode {
            TradingMode::Demo => &self.kalshi_demo_base_url,
            TradingMode::Paper | TradingMode::Live => &self.kalshi_prod_base_url,
        }
    }

    pub fn resolve_private_key_pem(&self) -> Result<String> {
        let inline = self.kalshi_private_key_pem.trim();
        if !inline.is_empty() {
            return Ok(inline.to_string());
        }
        let path = self.kalshi_private_key_path.trim();
        if !path.is_empty() {
            return Ok(fs::read_to_string(path)?);
        }
        anyhow::bail!("no Kalshi private key configured")
    }

    pub fn apply_speed_preset(&mut self, preset: SpeedPreset) {
        match preset {
            SpeedPreset::Turbo => {
                // Fast Taker IOC entry + Resting Maker TP exit (14 bps RT on wins!)
                self.poll_interval_ms = 250;
                self.ai_call_interval_sec = 5;
                self.cooldown_seconds = 5;
                self.signal_threshold = 0.18;
                self.prefer_maker_orders = false;
                self.take_profit_bps = 45.0;
                self.stop_loss_bps = 30.0;
                self.trailing_stop_bps = 16.0;
                self.max_hold_seconds = 240;
                self.max_spread_bps = 10.0;
                self.min_net_edge_bps = 8.0;
            }
            SpeedPreset::Fast => {
                // Maker-Both-Ways (2 bps in + 2 bps Maker TP = 4 bps total fee — 6x cheaper!)
                self.poll_interval_ms = 300;
                self.ai_call_interval_sec = 6;
                self.cooldown_seconds = 6;
                self.signal_threshold = 0.20;
                self.prefer_maker_orders = true;
                self.maker_order_ttl_sec = 12;
                self.take_profit_bps = 35.0;
                self.stop_loss_bps = 28.0;
                self.trailing_stop_bps = 14.0;
                self.max_hold_seconds = 300;
                self.max_spread_bps = 10.0;
                self.min_net_edge_bps = 8.0;
            }
            SpeedPreset::Balanced => {
                // Swing Maker-Both-Ways (4 bps RT fee, 65 bps TP / 38 bps SL / 10m hold)
                self.poll_interval_ms = 400;
                self.ai_call_interval_sec = 8;
                self.cooldown_seconds = 8;
                self.signal_threshold = 0.22;
                self.prefer_maker_orders = true;
                self.maker_order_ttl_sec = 15;
                self.take_profit_bps = 65.0;
                self.stop_loss_bps = 38.0;
                self.trailing_stop_bps = 18.0;
                self.max_hold_seconds = 600;
                self.max_spread_bps = 12.0;
                self.min_net_edge_bps = 12.0;
            }
        }
        self.sanitize();
    }

    /// Applies a partial JSON settings update from either:
    /// - a JSON object: `{"take_profit_bps": 40, "stop_loss_bps": 25}`
    /// - a JSON array of objects: `[{"take_profit_bps": 40}, {"stop_loss_bps": 25}]`
    /// - a JSON array of key/value entries: `[{"key": "take_profit_bps", "value": 40}]`
    /// Credentials (`kalshi_api_key_id`, `kalshi_private_key_pem`, `kalshi_private_key_path`)
    /// are protected and ignored so pasted tuning presets can never wipe or overwrite API keys.
    pub fn apply_json_patch(&mut self, raw: &str) -> Result<usize> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            anyhow::bail!("Paste a JSON object or JSON array first");
        }
        let parsed: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| anyhow::anyhow!("Invalid JSON: {}", e))?;

        let mut patch_map = serde_json::Map::new();
        match parsed {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    patch_map.insert(k, v);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    if let serde_json::Value::Object(obj) = item {
                        if let (Some(serde_json::Value::String(k)), Some(v)) =
                            (obj.get("key"), obj.get("value"))
                        {
                            patch_map.insert(k.clone(), v.clone());
                        } else {
                            for (k, v) in obj {
                                patch_map.insert(k, v);
                            }
                        }
                    } else {
                        anyhow::bail!("Array elements must be JSON objects");
                    }
                }
            }
            _ => anyhow::bail!("Expected a JSON object {{...}} or JSON array [...]"),
        }

        const PROTECTED_KEYS: &[&str] = &[
            "kalshi_api_key_id",
            "kalshi_private_key_pem",
            "kalshi_private_key_path",
        ];

        let mut base = serde_json::to_value(&*self)?;
        let base_obj = base
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("Internal config serialization error"))?;

        let mut applied = 0usize;
        for (k, v) in patch_map {
            if PROTECTED_KEYS.contains(&k.as_str()) {
                continue;
            }
            if base_obj.contains_key(&k) {
                base_obj.insert(k, v);
                applied += 1;
            }
        }
        if applied == 0 {
            anyhow::bail!("No recognized setting keys found in JSON");
        }

        let mut updated: Config = serde_json::from_value(base)
            .map_err(|e| anyhow::anyhow!("Invalid value type in JSON: {}", e))?;
        updated.sanitize();
        *self = updated;
        Ok(applied)
    }

    /// Exports all tunable strategy, risk, AI, and voice settings as pretty JSON (excluding API keys).
    pub fn export_tuning_json(&self) -> String {
        let mut val = serde_json::to_value(self).unwrap_or_default();
        if let Some(obj) = val.as_object_mut() {
            obj.remove("kalshi_api_key_id");
            obj.remove("kalshi_private_key_pem");
            obj.remove("kalshi_private_key_path");
        }
        serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedPreset {
    Turbo,
    Fast,
    Balanced,
}

#[derive(Clone)]
pub struct ConfigStore {
    path: PathBuf,
    inner: Arc<RwLock<Config>>,
}

impl ConfigStore {
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join("config.json");
        let mut cfg = Config::default();
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(parsed) = serde_json::from_slice::<Config>(&bytes) {
                cfg = parsed;
            }
        }
        cfg.sanitize();
        let store = Self {
            path,
            inner: Arc::new(RwLock::new(cfg.clone())),
        };
        let _ = store.save(&cfg);
        Ok(store)
    }

    pub fn get(&self) -> Config {
        self.inner.read().unwrap().clone()
    }

    pub fn save(&self, updated: &Config) -> Result<()> {
        let mut cp = updated.clone();
        cp.sanitize();
        {
            let mut guard = self.inner.write().unwrap();
            *guard = cp.clone();
        }
        let data = serde_json::to_vec_pretty(&cp)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, data)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn update<F: FnOnce(&mut Config)>(&self, f: F) -> Result<Config> {
        let mut cfg = self.get();
        f(&mut cfg);
        self.save(&cfg)?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_non_perp_ticker() {
        let mut cfg = Config::default();
        cfg.active_ticker = "KXBTC15M-26DEC101230-30".to_string();
        cfg.sanitize();
        assert_eq!(cfg.active_ticker, "KXBTCPERP");
    }

    #[test]
    fn applies_json_array_and_object_patches_safely() {
        let mut cfg = Config::default();
        cfg.kalshi_api_key_id = "KEEP-ME".into();

        // Array of key/value objects + direct field objects + protected key attempt
        let patch = r#"[
            {"take_profit_bps": 42.0},
            {"key": "stop_loss_bps", "value": 24.0},
            {"trailing_stop_bps": 0.0, "kalshi_api_key_id": "HACKED"}
        ]"#;
        let count = cfg.apply_json_patch(patch).unwrap();
        assert_eq!(count, 3);
        assert_eq!(cfg.take_profit_bps, 42.0);
        assert_eq!(cfg.stop_loss_bps, 24.0);
        assert_eq!(cfg.trailing_stop_bps, 0.0);
        assert_eq!(cfg.kalshi_api_key_id, "KEEP-ME");

        // Plain JSON object
        let count2 = cfg.apply_json_patch(r#"{"prefer_maker_orders": true, "max_leverage": 5.0}"#).unwrap();
        assert_eq!(count2, 2);
        assert!(cfg.prefer_maker_orders);
        assert_eq!(cfg.max_leverage, 5.0);
    }
}
