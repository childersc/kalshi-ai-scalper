use crate::config::{Config, ConfigStore, SpeedPreset, StrategyMode, TradingMode};
use crate::kalshi::{
    self, Client as KalshiClient, CreateMarginOrderRequest, MarginBalanceResponse, MarginPosition,
    Orderbook, PerpMarket, PerpTrade, Signer,
};
use crate::ledger::{ClosedTrade, ExecutionRecord, Ledger, OpenPosition, PerformanceStats};
use crate::ollama::{self, Client as OllamaClient, Decision, ModelInfo, PromptContext};
use crate::strategy::{
    self, ActivePositionView, MicrostructureSnapshot, MicrostructureTracker, PriceTick, QuantSignal,
};
use crate::updater::{self, UpdateInfo};
use crate::voice::{self, VoiceEngine};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub const APP_VERSION: &str = "4.5.7";

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub ts: DateTime<Utc>,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct PendingOrder {
    pub order_id: String,
    pub client_order_id: String,
    pub mode: String,
    pub ticker: String,
    pub side: String,
    pub book_side: String,
    pub qty: f64,
    pub price: f64,
    pub leverage: f64,
    pub expires_at: DateTime<Utc>,
    pub ai_confidence: f64,
    pub ai_reason: String,
    pub trigger_reason: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RestingTPOrder {
    pub order_id: String,
    pub client_order_id: String,
    pub mode: String,
    pub ticker: String,
    pub side: String,      // Position side: LONG or SHORT
    pub book_side: String, // Closing side: ask (for LONG) or bid (for SHORT)
    pub qty: f64,
    pub price: f64,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct AppSnapshot {
    pub version: String,
    pub running: bool,
    pub bot_status: String,
    pub pipeline_note: String,
    pub tick_seq: u64,
    pub updated_at: DateTime<Utc>,
    pub last_poll_error: String,
    pub last_poll_ms: u64,

    pub config: Config,
    pub kalshi_auth_ok: bool,
    pub kalshi_key_algo: String,
    pub live_balance_ready: bool,
    pub live_cash_usd: f64,
    pub live_equity_usd: f64,
    pub live_maint_margin_usd: f64,
    pub live_positions: Vec<MarginPosition>,

    pub all_markets: Vec<PerpMarket>,
    pub active_market: Option<PerpMarket>,
    pub active_book: Option<Orderbook>,
    pub recent_trades: Vec<PerpTrade>,
    pub price_history: Vec<PriceTick>,
    pub last_snap: MicrostructureSnapshot,
    pub last_quant: QuantSignal,

    pub ollama_connected: bool,
    pub ollama_timed_out: bool,
    pub ai_thinking: bool,
    pub ollama_models: Vec<ModelInfo>,
    pub last_ollama_error: String,
    pub last_ai: Option<Decision>,
    pub ai_history: Vec<Decision>,

    pub stats: PerformanceStats,
    pub open_positions: Vec<OpenPosition>,
    pub pending_orders: Vec<PendingOrder>,
    pub tp_orders: Vec<RestingTPOrder>,
    pub recent_closed_trades: Vec<ClosedTrade>,
    pub recent_executions: Vec<ExecutionRecord>,
    pub logs: Vec<LogEntry>,

    pub update_info: Option<UpdateInfo>,
    pub toast_message: Option<(String, bool, DateTime<Utc>)>,
    pub last_auto_tune_note: String,
}

struct EngineInner {
    running: bool,
    bot_status: String,
    pipeline_note: String,
    tick_seq: u64,
    last_poll_error: String,
    last_poll_ms: u64,

    kalshi_client: KalshiClient,
    kalshi_auth_ok: bool,
    kalshi_key_algo: String,
    live_balance_ready: bool,
    live_cash_usd: f64,
    live_equity_usd: f64,
    live_maint_margin_usd: f64,
    last_balance_sync: Option<Instant>,
    live_positions: Vec<MarginPosition>,
    maker_fees_by_ticker: HashMap<String, f64>,
    taker_fees_by_ticker: HashMap<String, f64>,

    all_markets: Vec<PerpMarket>,
    active_market: Option<PerpMarket>,
    active_book: Option<Orderbook>,
    recent_trades: Vec<PerpTrade>,
    tracker: MicrostructureTracker,
    bg_trackers: HashMap<String, MicrostructureTracker>,
    htf_ranges: HashMap<String, (f64, f64)>,
    htf_trends: HashMap<String, f64>,
    bg_scan_idx: usize,
    last_snap: MicrostructureSnapshot,
    last_quant: QuantSignal,

    ollama_client: OllamaClient,
    ollama_connected: bool,
    ollama_timed_out: bool,
    ollama_models: Vec<ModelInfo>,
    last_ollama_error: String,
    last_ai: Option<Decision>,
    ai_history: Vec<Decision>,
    last_ai_call_at: Option<Instant>,
    last_ai_call_was_exec: bool,
    last_entry_at: Option<Instant>,

    pending_orders: HashMap<String, PendingOrder>,
    tp_orders: HashMap<String, RestingTPOrder>,
    last_fill_poll: Option<Instant>,
    last_voice_signal_at: Option<Instant>,
    logs: Vec<LogEntry>,
    update_info: Option<UpdateInfo>,
    toast_message: Option<(String, bool, DateTime<Utc>)>,
    last_auto_tune_note: String,
    trades_since_auto_tune: usize,
}

#[derive(Clone)]
pub struct Engine {
    pub cfg_store: ConfigStore,
    pub ledger: Ledger,
    voice: Option<VoiceEngine>,
    inner: Arc<RwLock<EngineInner>>,
    snapshot: Arc<RwLock<Arc<AppSnapshot>>>,
    ai_thinking: Arc<AtomicBool>,
    exit_in_flight: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl Engine {
    pub fn new(cfg_store: ConfigStore, ledger: Ledger, voice: Option<VoiceEngine>) -> Self {
        let cfg = cfg_store.get();
        let (kc, auth_ok, algo) = build_kalshi_client(&cfg);
        let oc = OllamaClient::new(&cfg.ollama_url, cfg.ollama_timeout_sec);

        let inner = EngineInner {
            running: false,
            bot_status: "LIVE FEED READY — Click Start Bot to scalp".into(),
            pipeline_note: "Connecting to Kalshi Perps (/margin/*)...".into(),
            tick_seq: 0,
            last_poll_error: String::new(),
            last_poll_ms: 0,
            kalshi_client: kc,
            kalshi_auth_ok: auth_ok,
            kalshi_key_algo: algo,
            live_balance_ready: false,
            live_cash_usd: 0.0,
            live_equity_usd: 0.0,
            live_maint_margin_usd: 0.0,
            last_balance_sync: None,
            live_positions: Vec::new(),
            maker_fees_by_ticker: HashMap::new(),
            taker_fees_by_ticker: HashMap::new(),
            all_markets: Vec::new(),
            active_market: None,
            active_book: None,
            recent_trades: Vec::new(),
            tracker: MicrostructureTracker::new(600),
            bg_trackers: HashMap::new(),
            htf_ranges: HashMap::new(),
            htf_trends: HashMap::new(),
            bg_scan_idx: 0,
            last_snap: MicrostructureSnapshot::default(),
            last_quant: QuantSignal::default(),
            ollama_client: oc,
            ollama_connected: false,
            ollama_timed_out: false,
            ollama_models: Vec::new(),
            last_ollama_error: String::new(),
            last_ai: None,
            ai_history: Vec::new(),
            last_ai_call_at: None,
            last_ai_call_was_exec: false,
            last_entry_at: None,
            pending_orders: HashMap::new(),
            tp_orders: HashMap::new(),
            last_fill_poll: None,
            last_voice_signal_at: None,
            logs: Vec::new(),
            update_info: None,
            toast_message: None,
            last_auto_tune_note: String::new(),
            trades_since_auto_tune: 0,
        };

        let eng = Self {
            cfg_store,
            ledger,
            voice,
            inner: Arc::new(RwLock::new(inner)),
            snapshot: Arc::new(RwLock::new(Arc::new(AppSnapshot::default()))),
            ai_thinking: Arc::new(AtomicBool::new(false)),
            exit_in_flight: Arc::new(AtomicBool::new(false)),
            shutdown: Arc::new(AtomicBool::new(false)),
        };
        eng.add_log(
            "INFO",
            format!(
                "Native Rust Kalshi Perps Terminal v{} ready (zero browser, 200ms Position Guardian active).",
                APP_VERSION
            ),
        );
        eng.publish_snapshot();
        eng
    }

    pub fn update_htf_range(&self, ticker: &str, high: f64, low: f64) {
        if high > low && low > 0.0 {
            let key = ticker.to_uppercase();
            let mut g = self.inner.write().unwrap();
            g.htf_ranges.insert(key.clone(), (high, low));
            g.tracker.set_htf_range(ticker, high, low);
            if let Some(bg) = g.bg_trackers.get_mut(&key) {
                bg.set_htf_range(ticker, high, low);
            }
        }
    }

    pub fn update_htf_trend(&self, ticker: &str, trend_bps: f64) {
        if trend_bps.is_finite() {
            let key = ticker.to_uppercase();
            let mut g = self.inner.write().unwrap();
            g.htf_trends.insert(key.clone(), trend_bps);
            g.tracker.set_htf_trend(ticker, trend_bps);
            if let Some(bg) = g.bg_trackers.get_mut(&key) {
                bg.set_htf_trend(ticker, trend_bps);
            }
        }
    }

    pub fn speak_alert(&self, text: impl Into<String>) {
        let cfg = self.cfg_store.get();
        if !cfg.voice_enabled {
            return;
        }
        if let Some(v) = &self.voice {
            v.speak(text, cfg.voice_engine, cfg.voice_name, cfg.voice_volume);
        }
    }

    pub fn test_voice(&self) {
        let cfg = self.cfg_store.get();
        if let Some(v) = &self.voice {
            v.speak(
                "Kalshi Perps AI Scalper neural voice alerts are online and ready.",
                cfg.voice_engine,
                cfg.voice_name,
                cfg.voice_volume,
            );
        }
    }

    pub fn voice_status(&self) -> String {
        self.voice
            .as_ref()
            .map(|v| v.status_text())
            .unwrap_or_default()
    }

    pub fn voice_last_error(&self) -> String {
        self.voice
            .as_ref()
            .map(|v| v.last_error())
            .unwrap_or_default()
    }

    fn speak_trade_open(&self, side: &str, ticker: &str, is_maker: bool, reason: &str) {
        let inst = voice::spoken_ticker(ticker);
        let r_up = reason.to_uppercase();
        if r_up.contains("RANGE BOTTOM") {
            self.speak_alert(format!(
                "Entering long off the bottom of the range on {}.",
                inst
            ));
            return;
        }
        if r_up.contains("RANGE TOP") {
            self.speak_alert(format!(
                "Entering short off the top of the range on {}.",
                inst
            ));
            return;
        }
        let dir = if side.eq_ignore_ascii_case("LONG") {
            "Long"
        } else {
            "Short"
        };
        let style = if is_maker { "maker" } else { "market" };
        self.speak_alert(format!("{} {} {} filled.", dir, inst, style));
    }

    fn speak_trade_close(&self, ticker: &str, reason: &str, net_pnl: f64) {
        let inst = voice::spoken_ticker(ticker);
        let r_low = reason.to_lowercase();
        let prefix = if r_low.contains("stop loss") || r_low.contains("stop-loss") {
            "Stop loss hit"
        } else if r_low.contains("take profit") || r_low.contains("maker tp") {
            "Take profit hit"
        } else if r_low.contains("trailing") {
            "Trailing stop hit"
        } else {
            "Trade closed"
        };
        let abs_pnl = net_pnl.abs();
        let amount = if abs_pnl < 0.005 {
            "break even".to_string()
        } else if abs_pnl < 1.0 {
            let cents = (abs_pnl * 100.0).round() as i64;
            format!("{} cents", cents)
        } else {
            format!("{:.2} dollars", abs_pnl)
        };
        let outcome = if net_pnl > 0.004 {
            format!("win, plus {}", amount)
        } else if net_pnl < -0.004 {
            format!("loss, minus {}", amount)
        } else {
            "break even".to_string()
        };
        self.speak_alert(format!("{} on {}, {}.", prefix, inst, outcome));

        // Autonomous AI Self-Tuner: trigger every N closed trades automatically
        let cfg = self.cfg_store.get();
        if cfg.ai_auto_tune_enabled && cfg.ai_auto_tune_every_n_trades > 0 {
            let should_tune = {
                let mut g = self.inner.write().unwrap();
                g.trades_since_auto_tune += 1;
                if g.trades_since_auto_tune >= cfg.ai_auto_tune_every_n_trades {
                    g.trades_since_auto_tune = 0;
                    true
                } else {
                    false
                }
            };
            if should_tune {
                let eng = self.clone();
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        let _ = eng.run_ai_auto_tune().await;
                    });
                }
            }
        }
    }

    pub async fn run_ai_auto_tune(&self) -> Result<String> {
        let cfg = self.cfg_store.get();
        let recent = self.ledger.recent_closed_trades(cfg.mode.as_str(), 15);
        if recent.is_empty() {
            anyhow::bail!("Need at least 1 closed trade before AI Auto-Tune can optimize");
        }

        let (oc, snap_now) = {
            let g = self.inner.read().unwrap();
            (g.ollama_client.clone(), g.last_snap.clone())
        };

        let wins = recent.iter().filter(|t| t.result == "WIN").count();
        let losses = recent.iter().filter(|t| t.result == "LOSS").count();
        let timeouts = recent.iter().filter(|t| t.exit_reason.contains("Max hold")).count();
        let stop_losses = recent.iter().filter(|t| t.exit_reason.contains("Stop-loss")).count();
        let tps = recent.iter().filter(|t| t.exit_reason.contains("Take-profit") || t.exit_reason.contains("Maker TP")).count();
        let maker_exits = recent.iter().filter(|t| t.exit_style.eq_ignore_ascii_case("MAKER")).count();
        let avg_abs_move = recent.iter().map(|t| t.move_bps.abs()).sum::<f64>() / recent.len() as f64;
        let avg_peak_bps = recent
            .iter()
            .map(|t| if t.peak_bps > 0.0 { t.peak_bps } else { t.move_bps.max(0.0) })
            .sum::<f64>()
            / recent.len() as f64;
        let loser_peaks: Vec<f64> = recent
            .iter()
            .filter(|t| t.result == "LOSS")
            .map(|t| if t.peak_bps > 0.0 { t.peak_bps } else { t.move_bps.max(0.0) })
            .collect();
        let avg_loser_peak = if !loser_peaks.is_empty() {
            loser_peaks.iter().sum::<f64>() / loser_peaks.len() as f64
        } else {
            0.0
        };
        let total_fees: f64 = recent.iter().map(|t| t.total_fees_usd).sum();
        let total_net: f64 = recent.iter().map(|t| t.net_pnl_usd).sum();

        let report = format!(
            "RECENT {} TRADES: {}W-{}L | Net ${:+.4} | Fees ${:.4} | Avg |move| {:.1}bps | Avg Peak (MFE) +{:.1}bps | Avg Loser Peak +{:.1}bps | Exits: {} TP, {} SL, {} Max-Hold timeouts | Maker exits: {}/{}\n\
             CURRENT MARKET: {} | Vol {:.1}bps | MacroTrend {} ({:+.1}bps)\n\
             CURRENT CONFIG: take_profit_bps={}, stop_loss_bps={}, trailing_stop_bps={}, max_hold_seconds={}, signal_threshold={}, min_ai_confidence={}, cooldown_seconds={}, prefer_maker_orders={}",
            recent.len(), wins, losses, total_net, total_fees, avg_abs_move, avg_peak_bps, avg_loser_peak, tps, stop_losses, timeouts, maker_exits, recent.len(),
            cfg.active_ticker, snap_now.volatility_bps, snap_now.macro_trend, snap_now.macro_trend_bps,
            cfg.take_profit_bps, cfg.stop_loss_bps, cfg.trailing_stop_bps, cfg.max_hold_seconds,
            cfg.signal_threshold, cfg.min_ai_confidence, cfg.cooldown_seconds, cfg.prefer_maker_orders
        );

        let suggestion = oc.suggest_tuning_patch(&cfg.ollama_model, &report).await?;
        let mut updated_cfg = self.cfg_store.get();
        let count = updated_cfg.apply_json_patch(&suggestion.patch_json)?;
        // Guarantee Take-Profit ALWAYS clears round-trip fees with positive net P&L (even on Taker exits)
        let min_fee_positive_tp = (updated_cfg.default_taker_fee_bps + updated_cfg.default_maker_fee_bps + 6.0).max(20.0);
        if updated_cfg.take_profit_bps < min_fee_positive_tp {
            updated_cfg.take_profit_bps = min_fee_positive_tp;
        }
        // Guarantee positive Risk:Reward (SL can never exceed 85% of TP)
        let max_rr_sl = (updated_cfg.take_profit_bps * 0.85).max(16.0);
        if updated_cfg.stop_loss_bps > max_rr_sl {
            updated_cfg.stop_loss_bps = (max_rr_sl * 10.0).round() / 10.0;
        }
        self.cfg_store.save(&updated_cfg)?;

        let note = format!(
            "AI Auto-Tuned {} param(s): {} ({})",
            count, suggestion.reason, suggestion.patch_json
        );
        {
            let mut g = self.inner.write().unwrap();
            g.last_auto_tune_note = note.clone();
        }
        self.add_log("AI", format!("🧠 {}", note));
        self.set_toast(format!("🧠 AI Auto-Tuned {} setting(s)!", count), false);
        self.speak_alert("AI optimizer updated your scalping settings.");
        self.publish_snapshot();
        Ok(note)
    }

    pub fn snapshot(&self) -> Arc<AppSnapshot> {
        Arc::clone(&self.snapshot.read().unwrap())
    }

    pub fn set_toast(&self, msg: impl Into<String>, is_err: bool) {
        {
            let mut g = self.inner.write().unwrap();
            g.toast_message = Some((msg.into(), is_err, Utc::now()));
        }
        self.publish_snapshot();
    }

    pub fn add_log(&self, level: &str, msg: impl Into<String>) {
        let mut g = self.inner.write().unwrap();
        g.logs.insert(
            0,
            LogEntry {
                ts: Utc::now(),
                level: level.to_string(),
                message: msg.into(),
            },
        );
        if g.logs.len() > 250 {
            g.logs.truncate(250);
        }
    }

    pub fn publish_snapshot(&self) {
        let cfg = self.cfg_store.get();
        let mode_str = cfg.mode.as_str();
        let (live_cash, live_eq) = {
            let g = self.inner.read().unwrap();
            if g.live_balance_ready && cfg.mode != TradingMode::Paper {
                (Some(g.live_cash_usd), Some(g.live_equity_usd))
            } else {
                (None, None)
            }
        };
        let stats = self
            .ledger
            .stats(mode_str, cfg.starting_bankroll_usd, live_cash, live_eq);
        let open_positions = self.ledger.open_positions(mode_str);
        let recent_closed = self.ledger.recent_closed_trades(mode_str, 60);
        let recent_execs = self.ledger.recent_executions(mode_str, 80);

        let g = self.inner.read().unwrap();
        let snap = AppSnapshot {
            version: APP_VERSION.to_string(),
            running: g.running,
            bot_status: g.bot_status.clone(),
            pipeline_note: g.pipeline_note.clone(),
            tick_seq: g.tick_seq,
            updated_at: Utc::now(),
            last_poll_error: g.last_poll_error.clone(),
            last_poll_ms: g.last_poll_ms,
            config: cfg,
            kalshi_auth_ok: g.kalshi_auth_ok,
            kalshi_key_algo: g.kalshi_key_algo.clone(),
            live_balance_ready: g.live_balance_ready,
            live_cash_usd: g.live_cash_usd,
            live_equity_usd: g.live_equity_usd,
            live_maint_margin_usd: g.live_maint_margin_usd,
            live_positions: g.live_positions.clone(),
            all_markets: g.all_markets.clone(),
            active_market: g.active_market.clone(),
            active_book: g.active_book.clone(),
            recent_trades: g.recent_trades.clone(),
            price_history: g.tracker.history(),
            last_snap: g.last_snap.clone(),
            last_quant: g.last_quant.clone(),
            ollama_connected: g.ollama_connected,
            ollama_timed_out: g.ollama_timed_out,
            ai_thinking: self.ai_thinking.load(Ordering::Relaxed),
            ollama_models: g.ollama_models.clone(),
            last_ollama_error: g.last_ollama_error.clone(),
            last_ai: g.last_ai.clone(),
            ai_history: g.ai_history.clone(),
            stats,
            open_positions,
            pending_orders: g.pending_orders.values().cloned().collect(),
            tp_orders: g.tp_orders.values().cloned().collect(),
            recent_closed_trades: recent_closed,
            recent_executions: recent_execs,
            logs: g.logs.clone(),
            update_info: g.update_info.clone(),
            toast_message: g.toast_message.clone(),
            last_auto_tune_note: g.last_auto_tune_note.clone(),
        };
        drop(g);
        *self.snapshot.write().unwrap() = Arc::new(snap);
    }

    pub fn spawn_background_tasks(&self, rt: &tokio::runtime::Handle) {
        // 1. Initial discovery (markets, Ollama, GitHub update check, live balance)
        let e1 = self.clone();
        rt.spawn(async move {
            let _ = e1.refresh_markets().await;
            let _ = e1.check_ollama().await;
            let _ = e1.check_updates().await;
            let cfg = e1.cfg_store.get();
            if cfg.mode != TradingMode::Paper {
                let _ = e1.sync_margin_account().await;
            }
            if cfg.auto_resume_bot {
                if let Err(e) = e1.start_bot() {
                    e1.add_log("WARN", format!("Auto-resume skipped: {}", e));
                } else {
                    e1.add_log("INFO", "Auto-resumed bot from previous running state.");
                }
            }
        });

        // 3. Dedicated 200ms Position Guardian (NEVER blocked by UI, chart switching, or Ollama!)
        let e2 = self.clone();
        rt.spawn(async move {
            while !e2.shutdown.load(Ordering::Relaxed) {
                e2.run_position_guardian_tick().await;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });

        // 4. Multi-Instrument Concurrent Watchlist Scanner (scans all other enabled instruments!)
        let e4 = self.clone();
        rt.spawn(async move {
            while !e4.shutdown.load(Ordering::Relaxed) {
                e4.run_multi_instrument_scan_tick().await;
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        });

        // 3. Fast Active Market Data + Quant + Entry Loop
        let e3 = self.clone();
        rt.spawn(async move {
            while !e3.shutdown.load(Ordering::Relaxed) {
                let cfg = e3.cfg_store.get();
                let running = e3.inner.read().unwrap().running;
                if let Err(err) = e3.poll_once(running).await {
                    {
                        let mut g = e3.inner.write().unwrap();
                        g.last_poll_error = err.to_string();
                        g.pipeline_note = format!("Feed error: {}", err);
                    }
                    e3.add_log("WARN", format!("Perps feed error: {}", err));
                    e3.publish_snapshot();
                }
                let sleep_ms = cfg.poll_interval_ms.max(200);
                tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
            }
        });
    }

    pub fn stop_all_tasks(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }

    pub fn reload_clients(&self) {
        let cfg = self.cfg_store.get();
        let (kc, auth_ok, algo) = build_kalshi_client(&cfg);
        let oc = OllamaClient::new(&cfg.ollama_url, cfg.ollama_timeout_sec);
        {
            let mut g = self.inner.write().unwrap();
            g.kalshi_client = kc;
            g.kalshi_auth_ok = auth_ok;
            g.kalshi_key_algo = algo;
            g.ollama_client = oc;
            g.last_ollama_error.clear();
            g.ollama_timed_out = false;
            g.last_ai_call_at = None;
        }
        self.publish_snapshot();
    }

    pub async fn refresh_markets(&self) -> Result<usize> {
        let kc = self.inner.read().unwrap().kalshi_client.clone();
        let mut markets = kc.get_perp_markets(250).await?;
        markets.sort_by(|a, b| b.vol_24h_usd().total_cmp(&a.vol_24h_usd()));
        let count = markets.len();
        {
            let mut g = self.inner.write().unwrap();
            g.all_markets = markets;
        }
        self.publish_snapshot();
        Ok(count)
    }

    pub async fn check_updates(&self) -> Result<UpdateInfo> {
        let info = updater::check_latest(APP_VERSION).await?;
        let was_already_known = self
            .inner
            .read()
            .unwrap()
            .update_info
            .as_ref()
            .map(|u| u.latest_version == info.latest_version && u.update_available)
            .unwrap_or(false);
        {
            let mut g = self.inner.write().unwrap();
            g.update_info = Some(info.clone());
        }
        if info.update_available && !was_already_known {
            self.speak_alert(format!(
                "Update version {} is available.",
                info.latest_version.trim_start_matches('v')
            ));
        }
        self.publish_snapshot();
        Ok(info)
    }

    pub async fn apply_update(&self) -> Result<String> {
        self.stop_bot("Installing GitHub update...");
        let msg = updater::download_and_apply(APP_VERSION).await?;
        self.set_toast(msg.clone(), false);
        tokio::time::sleep(Duration::from_millis(400)).await;
        std::process::exit(0);
    }

    pub async fn check_ollama(&self) -> Result<Vec<ModelInfo>> {
        let oc = self.inner.read().unwrap().ollama_client.clone();
        match oc.list_models().await {
            Ok(models) => {
                {
                    let mut g = self.inner.write().unwrap();
                    g.ollama_connected = true;
                    g.ollama_timed_out = false;
                    g.ollama_models = models.clone();
                    g.last_ollama_error.clear();
                }
                if !models.is_empty() {
                    let cfg = self.cfg_store.get();
                    let matched = models.iter().find(|m| {
                        m.name.eq_ignore_ascii_case(&cfg.ollama_model)
                            || m.name
                                .to_lowercase()
                                .starts_with(&format!("{}:", cfg.ollama_model.to_lowercase()))
                    });
                    if let Some(m) = matched {
                        if cfg.ollama_model != m.name {
                            let _ = self.cfg_store.update(|c| c.ollama_model = m.name.clone());
                        }
                    } else if let Some(best) = ollama::pick_best_model(&models) {
                        let _ = self.cfg_store.update(|c| c.ollama_model = best.clone());
                        self.add_log("INFO", format!("Auto-selected local Ollama model: {}", best));
                    }
                } else {
                    self.inner.write().unwrap().last_ollama_error =
                        "Ollama is running, but no models are installed. Run: ollama pull qwen2.5:3b"
                            .into();
                }
                self.publish_snapshot();
                Ok(models)
            }
            Err(err) => {
                {
                    let mut g = self.inner.write().unwrap();
                    g.ollama_connected = false;
                    g.ollama_models.clear();
                    g.last_ollama_error = err.to_string();
                }
                self.publish_snapshot();
                Err(err)
            }
        }
    }

    pub async fn pull_ollama_model(&self, model: &str) -> Result<()> {
        let model = model.trim().to_string();
        self.set_toast(format!("Downloading {} via local Ollama (1-2 min)...", model), false);
        self.add_log("INFO", format!("Pulling fast Ollama model '{}' via /api/pull...", model));
        let oc = self.inner.read().unwrap().ollama_client.clone();
        oc.pull_model(&model).await?;
        let _ = self.cfg_store.update(|c| c.ollama_model = model.clone());
        let _ = self.check_ollama().await;
        self.reload_clients();
        self.set_toast(format!("Installed & selected {}! Ready for fast AI scalping.", model), false);
        self.add_log("INFO", format!("Installed & selected local Ollama model '{}'", model));
        Ok(())
    }

    pub async fn sync_margin_account(&self) -> Result<MarginBalanceResponse> {
        let kc = self.inner.read().unwrap().kalshi_client.clone();
        if kc.signer.is_none() {
            return Err(anyhow!("No Kalshi API Key / Private Key configured"));
        }
        let bal = kc.get_margin_balance(true).await?;
        let positions = kc.get_margin_positions("").await.unwrap_or_default();
        let fees = kc.get_margin_fee_tiers().await.ok();

        let cfg = self.cfg_store.get();
        let sub = bal
            .subaccount_balances
            .iter()
            .find(|s| s.subaccount == cfg.use_subaccount)
            .or_else(|| bal.subaccount_balances.first());
        let settled = kalshi::parse_f64(&bal.settled_funds);
        let mut avail = sub.map(|s| kalshi::parse_f64(&s.available_balance)).unwrap_or(0.0);
        let mut equity = sub.map(|s| kalshi::parse_f64(&s.account_equity)).unwrap_or(0.0);
        let maint = sub.map(|s| kalshi::parse_f64(&s.maintenance_margin)).unwrap_or(0.0);
        if avail == 0.0 && settled > 0.0 {
            avail = settled;
        }
        if equity == 0.0 && settled > 0.0 {
            equity = settled;
        }

        {
            let mut g = self.inner.write().unwrap();
            g.kalshi_auth_ok = true;
            g.live_balance_ready = true;
            g.live_cash_usd = avail;
            g.live_equity_usd = equity;
            g.live_maint_margin_usd = maint;
            g.last_balance_sync = Some(Instant::now());
            g.live_positions = positions;
            self.ledger.set_live_equity(equity);
            if let Some(f) = fees {
                for (k, v) in f.maker_fee_rates {
                    g.maker_fees_by_ticker.insert(k.to_uppercase(), v * 10_000.0);
                }
                for (k, v) in f.taker_fee_rates {
                    g.taker_fees_by_ticker.insert(k.to_uppercase(), v * 10_000.0);
                }
            }
        }
        self.publish_snapshot();
        Ok(bal)
    }

    pub async fn select_instrument(&self, ticker: &str) -> Result<()> {
        let t = ticker.trim().to_uppercase();
        if t.is_empty() || !t.contains("PERP") {
            return Err(anyhow!(
                "{} is not a valid Kalshi Perps ticker (must end in PERP, e.g. KXBTCPERP)",
                t
            ));
        }
        self.cfg_store.update(|c| c.active_ticker = t.clone())?;
        {
            let mut g = self.inner.write().unwrap();
            let cached_mkt = g
                .all_markets
                .iter()
                .find(|m| m.ticker.eq_ignore_ascii_case(&t))
                .cloned();
            g.tracker.reset(&t);
            g.active_market = cached_mkt;
            g.active_book = None;
            g.recent_trades.clear();
            g.last_poll_error.clear();
        }
        self.add_log("INFO", format!("Switched active Perp to {}", t));
        let _ = self.poll_once(false).await;
        Ok(())
    }

    pub fn start_bot(&self) -> Result<()> {
        let cfg = self.cfg_store.get();
        if cfg.mode != TradingMode::Paper && !self.inner.read().unwrap().kalshi_auth_ok {
            return Err(anyhow!(
                "{} mode requires a valid Kalshi API Key ID and Private Key in Settings",
                cfg.mode.as_str()
            ));
        }
        {
            let mut g = self.inner.write().unwrap();
            g.running = true;
            g.last_ai_call_at = None;
            g.bot_status = format!("TRADING ({} | {})", cfg.mode.as_str(), cfg.strategy_mode.label());
            g.pipeline_note = format!("Scanning {} ({}ms loop)...", cfg.active_ticker, cfg.poll_interval_ms);
        }
        let _ = self.cfg_store.update(|c| c.auto_resume_bot = true);
        self.add_log(
            "INFO",
            format!(
                "Bot STARTED [{} | {}] on {} ({}ms loop, max hold {}s)",
                cfg.mode.as_str(),
                cfg.strategy_mode.label(),
                cfg.active_ticker,
                cfg.poll_interval_ms,
                cfg.max_hold_seconds
            ),
        );
        self.set_toast(format!("Bot started on {}!", cfg.active_ticker), false);
        Ok(())
    }

    pub fn stop_bot(&self, reason: &str) {
        if !reason.contains("Installing GitHub update") {
            let _ = self.cfg_store.update(|c| c.auto_resume_bot = false);
        }
        {
            let mut g = self.inner.write().unwrap();
            g.running = false;
            if reason.is_empty() {
                g.bot_status = "PAUSED — Live Perps feed active".into();
                g.pipeline_note = "Trading paused. Click Start Bot to resume.".into();
            } else {
                g.bot_status = format!("HALTED: {}", reason);
                g.pipeline_note = format!("Halted: {}", reason);
            }
        }
        if reason.is_empty() {
            self.add_log("INFO", "Automated trading paused (live feed still running).");
        } else {
            self.add_log("WARN", format!("Bot halted: {}", reason));
            let r_low = reason.to_lowercase();
            if r_low.contains("loss") || r_low.contains("circuit") || r_low.contains("limit") {
                self.speak_alert(format!("Risk guard halt. {}", reason));
            }
        }
        self.publish_snapshot();
    }

    pub async fn emergency_kill_switch(&self, flatten: bool) -> Result<()> {
        self.stop_bot("EMERGENCY KILL SWITCH");
        self.speak_alert("Emergency kill switch activated. Cancelling all orders.");
        let cfg = self.cfg_store.get();
        {
            let mut g = self.inner.write().unwrap();
            g.pending_orders.clear();
            g.tp_orders.clear();
        }

        if cfg.mode != TradingMode::Paper {
            let kc = self.inner.read().unwrap().kalshi_client.clone();
            if kc.signer.is_some() {
                match kc.cancel_all_margin_orders().await {
                    Ok(_) => self.add_log("WARN", "Kill Switch: Cancelled ALL resting /margin/orders."),
                    Err(e) => self.add_log("ERROR", format!("Kill Switch cancel error: {}", e)),
                }
            }
        }

        if flatten {
            let open = self.ledger.open_positions(cfg.mode.as_str());
            for pos in open {
                if let Err(e) = self
                    .manual_close_position(&pos.ticker, "Emergency Kill Switch flatten")
                    .await
                {
                    self.add_log("WARN", format!("Kill Switch flatten {} failed: {}", pos.ticker, e));
                }
            }
        }
        self.set_toast("KILL SWITCH EXECUTED — All orders cancelled!", true);
        Ok(())
    }

    pub fn apply_speed_preset(&self, preset: SpeedPreset) {
        let name = match preset {
            SpeedPreset::Turbo => "TURBO (Taker in + Maker TP = 14bps, TP 45bps / 4m)",
            SpeedPreset::Fast => "MAKER 4BPS (2bps in + 2bps TP = 4bps, TP 35bps / 5m)",
            SpeedPreset::Balanced => "SWING 4BPS (Maker both ways, TP 65bps / 10m)",
        };
        if let Ok(cfg) = self.cfg_store.update(|c| c.apply_speed_preset(preset)) {
            self.add_log(
                "INFO",
                format!(
                    "Applied {} preset ({}ms loop, TP {:.0}bps / SL {:.0}bps)",
                    name, cfg.poll_interval_ms, cfg.take_profit_bps, cfg.stop_loss_bps
                ),
            );
            self.set_toast(format!("Speed preset {} applied!", name), false);
        }
    }

    pub fn set_hold_seconds(&self, secs: u64) {
        if self.cfg_store.update(|c| c.max_hold_seconds = secs).is_ok() {
            self.set_toast(format!("Max trade hold timer set to {}s", secs), false);
        }
    }

    pub async fn manual_trade(&self, action: &str, qty_override: f64) -> Result<()> {
        let cfg = self.cfg_store.get();
        let (mkt, ob) = {
            let g = self.inner.read().unwrap();
            (g.active_market.clone(), g.active_book.clone())
        };
        let mkt = mkt.ok_or_else(|| anyhow!("Waiting for live Perps market data"))?;
        let ob = ob.ok_or_else(|| anyhow!("Waiting for live Perps orderbook"))?;
        let side = match action.to_uppercase().as_str() {
            "LONG" | "BUY" => "LONG",
            "SHORT" | "SELL" => "SHORT",
            _ => return Err(anyhow!("Action must be LONG or SHORT")),
        };
        let px = if side == "LONG" {
            if ob.best_ask > 0.0 { ob.best_ask } else { ob.mid_price }
        } else if ob.best_bid > 0.0 {
            ob.best_bid
        } else {
            ob.mid_price
        };
        self.execute_entry(&cfg, &mkt, &ob, side, "TAKER", px, qty_override, 1.0, "Manual terminal order", "Manual trade")
            .await?;
        self.publish_snapshot();
        self.set_toast(format!("Executed manual {} on {}", side, mkt.ticker), false);
        Ok(())
    }

    pub async fn manual_close_position(&self, ticker: &str, reason: &str) -> Result<()> {
        let cfg = self.cfg_store.get();
        let mode_str = cfg.mode.as_str();
        let mut pos = if !ticker.is_empty() {
            self.ledger.get_position(mode_str, ticker)
        } else {
            self.ledger.get_position(mode_str, &cfg.active_ticker)
        };
        if pos.is_none() {
            pos = self.ledger.open_positions(mode_str).into_iter().next();
        }
        let pos = pos.ok_or_else(|| anyhow!("No open {} position to close", mode_str))?;

        let kc = self.inner.read().unwrap().kalshi_client.clone();
        let (mkt, ob) = {
            let g = self.inner.read().unwrap();
            let same = g
                .active_book
                .as_ref()
                .map(|b| b.ticker.eq_ignore_ascii_case(&pos.ticker))
                .unwrap_or(false);
            if same {
                (g.active_market.clone(), g.active_book.clone())
            } else {
                (None, None)
            }
        };
        let ob = match ob {
            Some(b) => b,
            None => kc.get_perp_orderbook(&pos.ticker, 5).await?,
        };
        let mkt = match mkt {
            Some(m) => Some(m),
            None => kc.get_perp_market(&pos.ticker).await.ok(),
        };
        let exit_px = if pos.side == "LONG" {
            if ob.best_bid > 0.0 { ob.best_bid } else { ob.mid_price }
        } else if ob.best_ask > 0.0 {
            ob.best_ask
        } else {
            ob.mid_price
        };
        let rsn = if reason.is_empty() { "Manual close" } else { reason };
        self.execute_exit(&cfg, mkt.as_ref(), &pos, exit_px, true, rsn)
            .await?;
        self.publish_snapshot();
        self.set_toast(format!("Closed {} position!", pos.ticker), false);
        Ok(())
    }

    pub fn trigger_ai_analysis_now(&self, rt: &tokio::runtime::Handle) -> Result<()> {
        let cfg = self.cfg_store.get();
        let (mkt, ob, snap, quant) = {
            let mut g = self.inner.write().unwrap();
            g.last_ai_call_at = None;
            (
                g.active_market.clone(),
                g.active_book.clone(),
                g.last_snap.clone(),
                g.last_quant.clone(),
            )
        };
        let mkt = mkt.ok_or_else(|| anyhow!("Waiting for live Perps data first"))?;
        let ob = ob.ok_or_else(|| anyhow!("Waiting for live Perps orderbook first"))?;
        let pos = self.ledger.get_position(cfg.mode.as_str(), &mkt.ticker);
        self.maybe_trigger_ollama_async(rt, cfg, mkt, ob, snap, quant, pos, false);
        Ok(())
    }

    /// Dedicated 200ms Position Guardian: ALWAYS marks & auto-closes ALL open positions across ALL tickers!
    async fn run_position_guardian_tick(&self) {
        let cfg = self.cfg_store.get();
        let open_list = self.ledger.open_positions(cfg.mode.as_str());
        if open_list.is_empty() {
            return;
        }
        let (running, kc, active_mkt, active_book) = {
            let g = self.inner.read().unwrap();
            (
                g.running,
                g.kalshi_client.clone(),
                g.active_market.clone(),
                g.active_book.clone(),
            )
        };

        let mut changed = false;
        for pos in open_list {
            let same_as_active = active_book
                .as_ref()
                .map(|b| b.ticker.eq_ignore_ascii_case(&pos.ticker))
                .unwrap_or(false);
            let (mkt, ob) = if same_as_active {
                (active_mkt.clone(), active_book.clone())
            } else {
                let (m_res, o_res) = tokio::join!(
                    kc.get_perp_market(&pos.ticker),
                    kc.get_perp_orderbook(&pos.ticker, 5)
                );
                (m_res.ok(), o_res.ok())
            };
            let Some(mut ob) = ob else {
                continue;
            };
            if let Some(ref m) = mkt {
                if ob.best_bid == 0.0 {
                    ob.best_bid = m.bid_f64();
                }
                if ob.best_ask == 0.0 {
                    ob.best_ask = m.ask_f64();
                }
                if ob.mid_price == 0.0 && ob.best_bid > 0.0 && ob.best_ask > 0.0 {
                    ob.mid_price = (ob.best_bid + ob.best_ask) * 0.5;
                }
            }

            let Some(updated_pos) =
                self.ledger
                    .update_mark(cfg.mode.as_str(), &pos.ticker, ob.best_bid, ob.best_ask, ob.mid_price)
            else {
                continue;
            };
            changed = true;

            if !running {
                continue;
            }
            let snap = MicrostructureSnapshot {
                ticker: pos.ticker.clone(),
                best_bid: ob.best_bid,
                best_ask: ob.best_ask,
                mid_price: ob.mid_price,
                ..Default::default()
            };
            let hold_sec = (Utc::now() - updated_pos.opened_at).num_milliseconds() as f64 / 1000.0;
            let exit_dec = strategy::evaluate_position_exit(
                &cfg,
                &snap,
                &ActivePositionView {
                    ticker: updated_pos.ticker.clone(),
                    side: updated_pos.side.clone(),
                    qty: updated_pos.qty,
                    entry_price: updated_pos.entry_price,
                    best_favorable_bps: updated_pos.best_favorable_bps,
                    hold_seconds: hold_sec.max(0.0),
                },
            );
            let defer_to_maker_tp = self.has_resting_tp_for(&updated_pos.ticker)
                && exit_dec.reason.starts_with("Take-profit hit")
                && exit_dec.unrealized_bps < cfg.take_profit_bps + 8.0;
            if exit_dec.should_exit
                && !defer_to_maker_tp
                && self
                    .exit_in_flight
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
                    .is_ok()
            {
                let res = self
                    .execute_exit(&cfg, mkt.as_ref(), &updated_pos, exit_dec.exit_price, exit_dec.use_taker, &exit_dec.reason)
                    .await;
                self.exit_in_flight.store(false, Ordering::SeqCst);
                if let Err(err) = res {
                    self.add_log(
                        "ERROR",
                        format!("Position Guardian exit ({}) failed: {}", updated_pos.ticker, err),
                    );
                }
                self.publish_snapshot();
            }
        }
        if changed {
            self.publish_snapshot();
        }
    }

    pub async fn poll_once(&self, trade_enabled: bool) -> Result<()> {
        let cfg = self.cfg_store.get();
        let t0 = Instant::now();
        let kc = self.inner.read().unwrap().kalshi_client.clone();

        let (m_res, o_res, t_res) = tokio::join!(
            kc.get_perp_market(&cfg.active_ticker),
            kc.get_perp_orderbook(&cfg.active_ticker, 10),
            kc.get_perp_trades(&cfg.active_ticker, 30),
        );
        let mkt = m_res.map_err(|e| anyhow!("get perp market {}: {}", cfg.active_ticker, e))?;
        let mut ob = o_res.map_err(|e| anyhow!("get perp book {}: {}", cfg.active_ticker, e))?;
        let trades = t_res.unwrap_or_default();
        let poll_ms = t0.elapsed().as_millis() as u64;

        if ob.best_bid == 0.0 {
            ob.best_bid = mkt.bid_f64();
        }
        if ob.best_ask == 0.0 {
            ob.best_ask = mkt.ask_f64();
        }
        if ob.best_bid > 0.0 && ob.best_ask > 0.0 {
            ob.mid_price = ((ob.best_bid + ob.best_ask) * 0.5 * 1_000_000.0).round() / 1_000_000.0;
            ob.spread = ((ob.best_ask - ob.best_bid) * 1_000_000.0).round() / 1_000_000.0;
            if ob.mid_price > 0.0 {
                ob.spread_bps = ((ob.spread / ob.mid_price) * 1_000_000.0).round() / 100.0;
            }
        }

        // Periodic balance sync in DEMO/LIVE mode
        if cfg.mode != TradingMode::Paper && kc.signer.is_some() {
            let needs_sync = self
                .inner
                .read()
                .unwrap()
                .last_balance_sync
                .map(|t| t.elapsed() > Duration::from_secs(2))
                .unwrap_or(true);
            if needs_sync {
                let e_bg = self.clone();
                tokio::spawn(async move {
                    let _ = e_bg.sync_margin_account().await;
                });
            }
        }

        let (maker_bps, taker_bps) = self.fee_rates_bps(&cfg, &cfg.active_ticker);
        let snap = {
            let mut g = self.inner.write().unwrap();
            g.tick_seq += 1;
            g.last_poll_error.clear();
            g.last_poll_ms = poll_ms;
            g.active_market = Some(mkt.clone());
            g.active_book = Some(ob.clone());
            g.recent_trades = trades.clone();
            let s = g.tracker.update(&mkt, &ob, &trades, maker_bps, taker_bps);
            g.last_snap = s.clone();
            s
        };

        self.ledger.update_mark(
            cfg.mode.as_str(),
            &cfg.active_ticker,
            ob.best_bid,
            ob.best_ask,
            ob.mid_price,
        );
        self.reconcile_pending_orders(&cfg, &ob, maker_bps).await;

        let quant_sig = strategy::evaluate_entry(&cfg, &mkt, &snap, maker_bps, taker_bps);
        {
            let mut g = self.inner.write().unwrap();
            g.last_quant = quant_sig.clone();
            if !trade_enabled {
                g.pipeline_note = format!(
                    "Live feed ({}ms | Tick #{}) — {}",
                    poll_ms, g.tick_seq, quant_sig.reason
                );
            }
        }

        if !trade_enabled {
            self.publish_snapshot();
            return Ok(());
        }

        let rt = tokio::runtime::Handle::current();

        // 1. If we already have an open position on the active ticker, manage it immediately
        if let Some(pos) = self.ledger.get_position(cfg.mode.as_str(), &cfg.active_ticker) {
            let hold_sec = (Utc::now() - pos.opened_at).num_milliseconds() as f64 / 1000.0;
            let exit_dec = strategy::evaluate_position_exit(
                &cfg,
                &snap,
                &ActivePositionView {
                    ticker: pos.ticker.clone(),
                    side: pos.side.clone(),
                    qty: pos.qty,
                    entry_price: pos.entry_price,
                    best_favorable_bps: pos.best_favorable_bps,
                    hold_seconds: hold_sec.max(0.0),
                },
            );
            self.set_pipeline_note(format!(
                "Managing {} {:.2} {} ({:+.1} bps | TP +{:.0} / SL -{:.0} bps)",
                pos.side, pos.qty, pos.ticker, exit_dec.unrealized_bps, cfg.take_profit_bps, cfg.stop_loss_bps
            ));
            let defer_to_maker_tp = self.has_resting_tp_for(&pos.ticker)
                && exit_dec.reason.starts_with("Take-profit hit")
                && exit_dec.unrealized_bps < cfg.take_profit_bps + 8.0;
            if exit_dec.should_exit
                && !defer_to_maker_tp
                && self
                    .exit_in_flight
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
                    .is_ok()
            {
                let res = self
                    .execute_exit(&cfg, Some(&mkt), &pos, exit_dec.exit_price, exit_dec.use_taker, &exit_dec.reason)
                    .await;
                self.exit_in_flight.store(false, Ordering::SeqCst);
                if let Err(err) = res {
                    self.add_log("ERROR", format!("Perps exit failed: {}", err));
                }
                self.publish_snapshot();
                return Ok(());
            }
            if cfg.strategy_mode != StrategyMode::QuantOnly {
                self.maybe_trigger_ollama_async(&rt, cfg, mkt, ob, snap, quant_sig, Some(pos), true);
            }
            self.publish_snapshot();
            return Ok(());
        }

        // 2. Circuit Breakers & Cooldown
        let stats = self.current_stats(&cfg);
        if stats.daily_net_pnl_usd <= -cfg.max_daily_loss_usd {
            self.stop_bot(&format!(
                "Daily loss limit hit (${:.2} <= -${:.2})",
                stats.daily_net_pnl_usd, cfg.max_daily_loss_usd
            ));
            return Ok(());
        }
        let last_entry_opt = { self.inner.read().unwrap().last_entry_at };
        if let Some(last_entry) = last_entry_opt {
            let cd = Duration::from_secs(cfg.cooldown_seconds);
            if last_entry.elapsed() < cd {
                let rem = (cd - last_entry.elapsed()).as_secs_f64();
                self.set_pipeline_note(format!("Post-trade cooldown: {:.1}s", rem));
                self.publish_snapshot();
                return Ok(());
            }
        }
        if self.has_pending_order_for(&cfg.active_ticker) {
            self.set_pipeline_note("Waiting for resting MAKER limit order fill...".into());
            self.publish_snapshot();
            return Ok(());
        }

        // 3. Entry Flow by StrategyMode
        match cfg.strategy_mode {
            StrategyMode::QuantOnly => {
                if quant_sig.setup_triggered
                    && (quant_sig.action == "LONG" || quant_sig.action == "SHORT")
                {
                    self.set_pipeline_note(format!(
                        "⚡ Quant triggered {} ({:+.2}) — executing...",
                        quant_sig.action, quant_sig.score
                    ));
                    if let Err(e) = self
                        .execute_entry(
                            &cfg,
                            &mkt,
                            &ob,
                            &quant_sig.action,
                            &quant_sig.entry_style,
                            quant_sig.target_price,
                            0.0,
                            quant_sig.score.abs(),
                            &quant_sig.reason,
                            "Quant 0ms microstructure signal",
                        )
                        .await
                    {
                        self.add_log("WARN", format!("Entry skipped: {}", e));
                    }
                } else {
                    self.set_pipeline_note(format!("Quant ({}ms): {}", poll_ms, quant_sig.reason));
                }
            }

            StrategyMode::HybridAI => {
                if quant_sig.setup_triggered {
                    // Zero-latency fast-path: if fresh cached Ollama bias matches quant, execute in 0ms!
                    let cached_ai = self.inner.read().unwrap().last_ai.clone();
                    let max_age_sec = (cfg.ai_call_interval_sec * 3).max(20) as i64;
                    let cached_ok = cached_ai.as_ref().map(|d| {
                        (Utc::now() - d.timestamp).num_seconds() <= max_age_sec
                            && d.action == quant_sig.action
                            && d.confidence >= cfg.min_ai_confidence
                    }).unwrap_or(false);

                    if cached_ok {
                        let d = cached_ai.unwrap();
                        let style = if cfg.prefer_maker_orders { &d.entry_style } else { "TAKER" };
                        self.set_pipeline_note(format!(
                            "⚡ Instant Hybrid {} (cached Ollama {:.0}% + quant {:+.2})",
                            quant_sig.action,
                            d.confidence * 100.0,
                            quant_sig.score
                        ));
                        if let Err(e) = self
                            .execute_entry(
                                &cfg,
                                &mkt,
                                &ob,
                                &quant_sig.action,
                                style,
                                quant_sig.target_price,
                                0.0,
                                d.confidence,
                                &d.reasoning,
                                "Instant Hybrid (cached Ollama bias + quant)",
                            )
                            .await
                        {
                            self.add_log("WARN", format!("Instant Hybrid entry skipped: {}", e));
                        }
                        self.maybe_trigger_ollama_async(&rt, cfg, mkt, ob, snap, quant_sig, None, false);
                    } else {
                        self.set_pipeline_note(format!(
                            "Quant {} ({:+.2}) -> Consulting Ollama ({})...",
                            quant_sig.action, quant_sig.score, cfg.ollama_model
                        ));
                        self.maybe_trigger_ollama_async(&rt, cfg, mkt, ob, snap, quant_sig, None, true);
                    }
                } else {
                    self.set_pipeline_note(format!(
                        "Scanning {} ({}ms) — {}",
                        cfg.active_ticker, poll_ms, quant_sig.reason
                    ));
                    if snap.tick_count >= 3 && snap.best_bid > 0.0 && snap.best_ask > 0.0 {
                        self.maybe_trigger_ollama_async(&rt, cfg, mkt, ob, snap, quant_sig, None, false);
                    }
                }
            }

            StrategyMode::AIAutonomous => {
                if mkt.is_tradable()
                    && snap.best_bid > 0.0
                    && snap.best_ask > 0.0
                    && snap.spread_bps <= cfg.max_spread_bps
                {
                    self.set_pipeline_note(format!(
                        "AI Autonomous ({}) • every {}s",
                        cfg.ollama_model, cfg.ai_call_interval_sec
                    ));
                    self.maybe_trigger_ollama_async(&rt, cfg, mkt, ob, snap, quant_sig, None, true);
                } else {
                    self.set_pipeline_note(format!("AI Autonomous waiting: {}", quant_sig.reason));
                }
            }
        }

        self.publish_snapshot();
        Ok(())
    }

    fn maybe_trigger_ollama_async(
        &self,
        rt: &tokio::runtime::Handle,
        cfg: Config,
        mkt: PerpMarket,
        _ob: Orderbook,
        snap: MicrostructureSnapshot,
        quant_sig: QuantSignal,
        pos: Option<OpenPosition>,
        allow_execute: bool,
    ) {
        if cfg.ollama_model.trim().is_empty() {
            self.inner.write().unwrap().last_ollama_error =
                "No Ollama model selected (run: ollama pull qwen2.5:3b)".into();
            return;
        }
        {
            let g = self.inner.read().unwrap();
            if let Some(last) = g.last_ai_call_at {
                let interval = Duration::from_secs(cfg.ai_call_interval_sec);
                if last.elapsed() < interval && !(allow_execute && !g.last_ai_call_was_exec) {
                    return;
                }
            }
        }
        if self
            .ai_thinking
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        {
            let mut g = self.inner.write().unwrap();
            g.last_ai_call_at = Some(Instant::now());
            g.last_ai_call_was_exec = allow_execute;
        }
        self.publish_snapshot();

        let stats = self.current_stats(&cfg);
        let mut pctx = PromptContext {
            ticker: mkt.ticker.clone(),
            asset_class: mkt.asset_class.clone(),
            leverage: strategy::effective_leverage(&cfg, Some(&mkt)),
            best_bid: snap.best_bid,
            best_ask: snap.best_ask,
            mid_price: snap.mid_price,
            basis_bps: snap.basis_bps,
            spread_bps: snap.spread_bps,
            obi: snap.obi,
            tape_delta: snap.tape_delta,
            ema_diff_bps: snap.ema_diff_bps,
            macro_trend: if snap.macro_trend.is_empty() { "FLAT".into() } else { snap.macro_trend.clone() },
            macro_trend_bps: snap.macro_trend_bps,
            allowed_bias: cfg.direction_bias.short_label().to_string(),
            rsi14: snap.rsi14,
            z_score: snap.z_score,
            taker_rt_fee_bps: snap.taker_rt_fee_bps,
            quant_suggestion: quant_sig.action.clone(),
            quant_score: quant_sig.score,
            available_cash_usd: stats.available_cash_usd,
            max_margin_usd: cfg.max_margin_per_trade_usd,
            default_tp_bps: cfg.take_profit_bps,
            default_sl_bps: cfg.stop_loss_bps,
            ..Default::default()
        };
        if let Some(ref p) = pos {
            pctx.has_position = true;
            pctx.position_side = p.side.clone();
            pctx.position_qty = p.qty;
            pctx.position_pnl_bps = p.unrealized_bps;
            pctx.position_hold_sec = (Utc::now() - p.opened_at).num_seconds().max(0) as f64;
        }

        let eng = self.clone();
        rt.spawn(async move {
            let oc = eng.inner.read().unwrap().ollama_client.clone();
            let res = oc
                .decide_scalp(&cfg.ollama_model, cfg.ollama_temperature, &pctx)
                .await;
            eng.ai_thinking.store(false, Ordering::SeqCst);

            let dec = match res {
                Ok(d) => d,
                Err(err) => {
                    let msg = err.to_string();
                    let is_timeout = msg.to_lowercase().contains("timed out")
                        || msg.to_lowercase().contains("timeout")
                        || msg.to_lowercase().contains("deadline");
                    {
                        let mut g = eng.inner.write().unwrap();
                        if is_timeout {
                            g.ollama_connected = true;
                            g.ollama_timed_out = true;
                            g.last_ollama_error = msg.clone();
                        } else {
                            g.ollama_connected = false;
                            g.ollama_timed_out = false;
                            g.last_ollama_error = format!("Model '{}' error: {}", cfg.ollama_model, msg);
                        }
                    }
                    eng.add_log("WARN", format!("Ollama ({}) failed: {}", cfg.ollama_model, msg));
                    eng.publish_snapshot();
                    return;
                }
            };

            let (still_running, latest_mkt, latest_book, latest_snap) = {
                let mut g = eng.inner.write().unwrap();
                g.ollama_connected = true;
                g.ollama_timed_out = false;
                g.last_ollama_error.clear();
                g.last_ai = Some(dec.clone());
                g.ai_history.insert(0, dec.clone());
                if g.ai_history.len() > 25 {
                    g.ai_history.truncate(25);
                }
                (g.running, g.active_market.clone(), g.active_book.clone(), g.last_snap.clone())
            };

            eng.add_log(
                "AI",
                format!(
                    "[{} | {}ms] {} ({:.0}%, {}): {}",
                    dec.model,
                    dec.latency_ms,
                    dec.action,
                    dec.confidence * 100.0,
                    dec.entry_style,
                    dec.reasoning
                ),
            );

            if (dec.action == "LONG" || dec.action == "SHORT") && dec.confidence >= 0.72 {
                let should_announce = {
                    let mut g = eng.inner.write().unwrap();
                    let ok = g
                        .last_voice_signal_at
                        .map(|t| t.elapsed() >= Duration::from_secs(45))
                        .unwrap_or(true);
                    if ok {
                        g.last_voice_signal_at = Some(Instant::now());
                    }
                    ok
                };
                if should_announce {
                    let dir = if dec.action == "LONG" { "long" } else { "short" };
                    let inst = latest_mkt
                        .as_ref()
                        .map(|m| voice::spoken_ticker(&m.ticker))
                        .unwrap_or_else(|| "Perp".to_string());
                    eng.speak_alert(format!(
                        "High confidence AI {} signal on {}, {} percent.",
                        dir,
                        inst,
                        (dec.confidence * 100.0).round() as i64
                    ));
                }
            }

            if !allow_execute || !still_running {
                eng.publish_snapshot();
                return;
            }
            let (Some(lmkt), Some(lbook)) = (latest_mkt, latest_book) else {
                eng.publish_snapshot();
                return;
            };
            if lmkt.ticker != mkt.ticker {
                eng.publish_snapshot();
                return;
            }

            let cur_cfg = eng.cfg_store.get();
            let cur_pos = eng.ledger.get_position(cur_cfg.mode.as_str(), &lmkt.ticker);

            if dec.action == "EXIT" && cur_pos.is_some() {
                // Do NOT panic-close open positions on short-term AI flow flickers;
                // let our resting Maker TP, Stop Loss, Trailing Stop, and Max Hold Timer manage exits cleanly.
                eng.publish_snapshot();
                return;
            }

            if cur_pos.is_none() && (dec.action == "LONG" || dec.action == "SHORT") {
                let (exec_side, auto_faded) = strategy::apply_auto_regime(&latest_snap, &dec.action);
                if let Err(reason) = strategy::is_direction_allowed(cur_cfg.direction_bias, &latest_snap, exec_side) {
                    eng.add_log("INFO", format!("AI {} blocked: {}", exec_side, reason));
                    eng.publish_snapshot();
                    return;
                }
                if dec.confidence < cur_cfg.min_ai_confidence {
                    eng.add_log(
                        "INFO",
                        format!(
                            "AI {} ignored: conf {:.0}% < min {:.0}%",
                            exec_side,
                            dec.confidence * 100.0,
                            cur_cfg.min_ai_confidence * 100.0
                        ),
                    );
                    eng.publish_snapshot();
                    return;
                }
                if cur_cfg.strategy_mode == StrategyMode::HybridAI && exec_side != quant_sig.action {
                    eng.add_log(
                        "INFO",
                        format!(
                            "Hybrid veto: AI wanted {} while quant wanted {}",
                            exec_side, quant_sig.action
                        ),
                    );
                    eng.publish_snapshot();
                    return;
                }
                if eng.has_pending_order_for(&lmkt.ticker) {
                    eng.publish_snapshot();
                    return;
                }
                let style = if cur_cfg.prefer_maker_orders {
                    dec.entry_style.as_str()
                } else {
                    "TAKER"
                };
                let target_px = if quant_sig.target_price > 0.0 && quant_sig.action == exec_side {
                    quant_sig.target_price
                } else if exec_side == "LONG" {
                    if style == "MAKER" { lbook.best_bid } else { lbook.best_ask }
                } else if style == "MAKER" {
                    lbook.best_ask
                } else {
                    lbook.best_bid
                };
                let trig = if auto_faded {
                    "Ollama AI [AUTO-FADE CHOP]"
                } else {
                    "Ollama AI [TREND MOMENTUM]"
                };
                if let Err(e) = eng
                    .execute_entry(
                        &cur_cfg,
                        &lmkt,
                        &lbook,
                        exec_side,
                        style,
                        target_px,
                        0.0,
                        dec.confidence,
                        &dec.reasoning,
                        trig,
                    )
                    .await
                {
                    eng.add_log("WARN", format!("AI entry skipped: {}", e));
                }
            }
            eng.publish_snapshot();
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_entry(
        &self,
        cfg: &Config,
        mkt: &PerpMarket,
        _ob: &Orderbook,
        side: &str,
        style: &str,
        target_price: f64,
        qty_override: f64,
        ai_conf: f64,
        ai_reason: &str,
        trigger_reason: &str,
    ) -> Result<()> {
        // Hard Range Guard for all automated entries (blocks mid-range & wrong-edge entries across Quant, Hybrid, AI, AND Multi-Scanner!)
        if qty_override == 0.0 {
            let tkr_key = mkt.ticker.to_uppercase();
            let (htf_opt, htf_trend_opt, snap_opt) = {
                let g = self.inner.read().unwrap();
                let htf = g.htf_ranges.get(&tkr_key).copied();
                let htf_t = g.htf_trends.get(&tkr_key).copied();
                let s = if g.last_snap.ticker.eq_ignore_ascii_case(&mkt.ticker) {
                    Some(g.last_snap.clone())
                } else {
                    None
                };
                (htf, htf_t, s)
            };
            let is_trending = htf_trend_opt
                .map(|b| b.abs() >= 6.0)
                .unwrap_or_else(|| snap_opt.as_ref().map(|s| s.macro_trend != "FLAT").unwrap_or(false));
            if !is_trending {
            if let Some((rh, rl)) = htf_opt {
                let span = (rh - rl).max(0.0);
                let width_bps = if target_price > 0.0 { (span / target_price) * 10_000.0 } else { 0.0 };
                if span > 1e-12 && width_bps >= 3.0 {
                    let raw_pos_pct = (target_price - rl) / span * 100.0;
                    // Only enforce range guard while price is STILL inside the range (not broken out!)
                    if (-5.0..=105.0).contains(&raw_pos_pct) {
                        let pos_pct = raw_pos_pct.clamp(0.0, 100.0);
                        if pos_pct > 22.0 && pos_pct < 78.0 {
                            return Err(anyhow!(
                                "45m Range Guard: {} is mid-range at {:.0}% (${:.4}-${:.4}) — blocked {}",
                                mkt.ticker, pos_pct, rl, rh, side
                            ));
                        }
                        if side == "LONG" && pos_pct >= 78.0 {
                            return Err(anyhow!(
                                "45m Range Guard: blocked LONG at 45m Range Top ({:.0}%) on {}",
                                pos_pct, mkt.ticker
                            ));
                        }
                        if side == "SHORT" && pos_pct <= 22.0 {
                            return Err(anyhow!(
                                "45m Range Guard: blocked SHORT at 45m Range Bottom ({:.0}%) on {}",
                                pos_pct, mkt.ticker
                            ));
                        }
                    }
                }
            } else if let Some(s) = snap_opt {
                if s.is_ranging {
                    if s.range_pos_pct > 22.0 && s.range_pos_pct < 78.0 {
                        return Err(anyhow!(
                            "Range Guard: {} is ranging ({:.1}bps wide) — blocked mid-range {} at {:.0}%",
                            mkt.ticker, s.range_width_bps, side, s.range_pos_pct
                        ));
                    }
                    if side == "LONG" && s.range_pos_pct >= 78.0 {
                        return Err(anyhow!(
                            "Range Guard: blocked LONG at Range Top ({:.0}%) on {}",
                            s.range_pos_pct, mkt.ticker
                        ));
                    }
                    if side == "SHORT" && s.range_pos_pct <= 22.0 {
                        return Err(anyhow!(
                            "Range Guard: blocked SHORT at Range Bottom ({:.0}%) on {}",
                            s.range_pos_pct, mkt.ticker
                        ));
                    }
                }
            }
            }
        }

        let book_side = if side == "LONG" { "bid" } else { "ask" };
        let tick_size = if mkt.tick_size.is_empty() { "0.0001" } else { &mkt.tick_size };
        let price = kalshi::snap_tick(target_price, tick_size);
        let stats = self.current_stats(cfg);

        let (qty, margin_req, eff_lev) = if qty_override > 0.0 {
            let q = kalshi::snap_quantity(qty_override, &mkt.minimum_quantity, mkt.fractional_trading_enabled);
            let lev = strategy::effective_leverage(cfg, Some(mkt));
            (q, (q * price) / lev, lev)
        } else {
            strategy::calculate_position_size(cfg, mkt, price, stats.available_cash_usd, stats.locked_margin_usd)
        };
        if qty <= 0.0 {
            return Err(anyhow!(
                "Insufficient margin for min qty {} on {} @ ${:.4}",
                mkt.minimum_quantity,
                mkt.ticker,
                price
            ));
        }
        if margin_req > stats.available_cash_usd + 0.05 {
            return Err(anyhow!(
                "Margin ${:.2} exceeds available cash ${:.2}",
                margin_req,
                stats.available_cash_usd
            ));
        }

        let (maker_bps, taker_bps) = self.fee_rates_bps(cfg, &mkt.ticker);
        let is_maker = style.eq_ignore_ascii_case("MAKER") && cfg.prefer_maker_orders;
        let cid = kalshi::new_client_order_id();

        if cfg.mode == TradingMode::Paper {
            let rate = if is_maker { maker_bps } else { taker_bps };
            let fee = kalshi::estimate_perp_fee_usd(qty, price, rate);
            if is_maker {
                let po = PendingOrder {
                    order_id: format!("PAPER-{}", &cid[..8]),
                    client_order_id: cid,
                    mode: "PAPER".into(),
                    ticker: mkt.ticker.clone(),
                    side: side.into(),
                    book_side: book_side.into(),
                    qty,
                    price,
                    leverage: eff_lev,
                    expires_at: Utc::now() + chrono::Duration::seconds(cfg.maker_order_ttl_sec as i64),
                    ai_confidence: ai_conf,
                    ai_reason: ai_reason.into(),
                    trigger_reason: trigger_reason.into(),
                };
                self.inner.write().unwrap().pending_orders.insert(po.order_id.clone(), po);
                self.add_log("TRADE", format!("[PAPER] Resting MAKER {} {:.2} {} @ ${:.4}", side, qty, mkt.ticker, price));
            } else {
                let opened = self.ledger.record_open(ExecutionRecord {
                    id: String::new(),
                    timestamp: Utc::now(),
                    mode: "PAPER".into(),
                    action: "OPEN".into(),
                    order_id: format!("PAPER-{}", &cid[..8]),
                    client_order_id: cid,
                    ticker: mkt.ticker.clone(),
                    side: side.into(),
                    book_side: book_side.into(),
                    style: "TAKER".into(),
                    qty,
                    price,
                    notional_usd: qty * price,
                    leverage: eff_lev,
                    fee_usd: fee,
                    ai_confidence: ai_conf,
                    ai_reason: ai_reason.into(),
                    trigger_reason: trigger_reason.into(),
                })?;
                self.add_log(
                    "TRADE",
                    format!(
                        "[PAPER] OPEN {} {:.2} {} @ ${:.4} (margin ${:.2}, {:.1}x, fee ${:.4})",
                        side, qty, mkt.ticker, price, margin_req, eff_lev, fee
                    ),
                );
                self.speak_trade_open(side, &mkt.ticker, false, &format!("{} {}", ai_reason, trigger_reason));
                self.place_maker_tp_order(cfg, Some(mkt), &opened).await;
            }
            self.inner.write().unwrap().last_entry_at = Some(Instant::now());
            return Ok(());
        }

        // DEMO / LIVE order via POST /margin/orders
        let kc = self.inner.read().unwrap().kalshi_client.clone();
        let tick = kalshi::parse_f64(tick_size).max(0.0001);
        let order_px = if is_maker {
            price
        } else if book_side == "bid" {
            kalshi::snap_tick(price + tick * 2.0, tick_size)
        } else {
            kalshi::snap_tick((price - tick * 2.0).max(tick), tick_size)
        };
        let req = CreateMarginOrderRequest {
            client_order_id: cid,
            ticker: mkt.ticker.clone(),
            side: book_side.into(),
            count: kalshi::format_count(qty),
            price: kalshi::format_price_for_tick(order_px, tick_size),
            time_in_force: if is_maker { "good_till_canceled" } else { "immediate_or_cancel" }.into(),
            self_trade_prevention_type: "taker_at_cross".into(),
            post_only: is_maker,
            cancel_order_on_pause: true,
            reduce_only: false,
            expiration_time: if is_maker {
                Some((Utc::now() + chrono::Duration::seconds(cfg.maker_order_ttl_sec as i64)).timestamp())
            } else {
                None
            },
            market_version: if mkt.market_version > 0 { Some(mkt.market_version) } else { None },
            subaccount: if cfg.use_subaccount > 0 { Some(cfg.use_subaccount) } else { None },
        };

        let resp = kc.create_margin_order(&req).await?;
        let filled_qty = kalshi::parse_f64(&resp.fill_count);
        let rem_qty = kalshi::parse_f64(&resp.remaining_count);
        let fill_px = {
            let p = kalshi::parse_f64(&resp.average_fill_price);
            if p > 0.0 { p } else { price }
        };
        let mut total_fee = kalshi::parse_f64(&resp.average_fee_paid) * filled_qty;
        if total_fee == 0.0 && filled_qty > 0.0 {
            total_fee = kalshi::estimate_perp_fee_usd(
                filled_qty,
                fill_px,
                if is_maker { maker_bps } else { taker_bps },
            );
        }

        if filled_qty > 0.0 {
            let opened = self.ledger.record_open(ExecutionRecord {
                id: String::new(),
                timestamp: Utc::now(),
                mode: cfg.mode.as_str().into(),
                action: "OPEN".into(),
                order_id: resp.order_id.clone(),
                client_order_id: resp.client_order_id.clone(),
                ticker: mkt.ticker.clone(),
                side: side.into(),
                book_side: book_side.into(),
                style: if is_maker { "MAKER" } else { "TAKER" }.into(),
                qty: filled_qty,
                price: fill_px,
                notional_usd: filled_qty * fill_px,
                leverage: eff_lev,
                fee_usd: total_fee,
                ai_confidence: ai_conf,
                ai_reason: ai_reason.into(),
                trigger_reason: trigger_reason.into(),
            })?;
            self.add_log(
                "TRADE",
                format!(
                    "[{}] FILLED OPEN {} {:.2} {} @ ${:.4} (fee ${:.4})",
                    cfg.mode.as_str(),
                    side,
                    filled_qty,
                    mkt.ticker,
                    fill_px,
                    total_fee
                ),
            );
            // Immediately post resting Maker Take-Profit (2 bps fee instead of 12 bps!)
            self.speak_trade_open(side, &mkt.ticker, is_maker, &format!("{} {}", ai_reason, trigger_reason));
            self.place_maker_tp_order(cfg, Some(mkt), &opened).await;
        }
        if rem_qty > 0.0 && is_maker {
            let po = PendingOrder {
                order_id: resp.order_id.clone(),
                client_order_id: resp.client_order_id,
                mode: cfg.mode.as_str().into(),
                ticker: mkt.ticker.clone(),
                side: side.into(),
                book_side: book_side.into(),
                qty: rem_qty,
                price,
                leverage: eff_lev,
                expires_at: Utc::now() + chrono::Duration::seconds(cfg.maker_order_ttl_sec as i64),
                ai_confidence: ai_conf,
                ai_reason: ai_reason.into(),
                trigger_reason: trigger_reason.into(),
            };
            self.inner.write().unwrap().pending_orders.insert(po.order_id.clone(), po);
            self.add_log(
                "TRADE",
                format!(
                    "[{}] Resting MAKER {} {:.2} {} @ ${:.4} (2 bps fee, TTL {}s)",
                    cfg.mode.as_str(),
                    side,
                    rem_qty,
                    mkt.ticker,
                    price,
                    cfg.maker_order_ttl_sec
                ),
            );
        }
        self.inner.write().unwrap().last_entry_at = Some(Instant::now());
        Ok(())
    }

    async fn execute_exit(
        &self,
        cfg: &Config,
        mkt: Option<&PerpMarket>,
        pos: &OpenPosition,
        target_price: f64,
        use_taker: bool,
        reason: &str,
    ) -> Result<()> {
        // Cancel any resting Maker Take-Profit order first so reduce_only IOC never collides!
        self.cancel_maker_tp_order(cfg, &pos.ticker).await;

        let tick_size = mkt
            .map(|m| if m.tick_size.is_empty() { "0.0001" } else { m.tick_size.as_str() })
            .unwrap_or("0.0001");
        let price = kalshi::snap_tick(target_price, tick_size);
        let book_side = if pos.side == "SHORT" { "bid" } else { "ask" };
        let cid = kalshi::new_client_order_id();
        let (maker_bps, taker_bps) = self.fee_rates_bps(cfg, &pos.ticker);

        if cfg.mode == TradingMode::Paper {
            let rate = if use_taker { taker_bps } else { maker_bps };
            let fee = kalshi::estimate_perp_fee_usd(pos.qty, price, rate);
            let closed = self.ledger.record_close(ExecutionRecord {
                id: String::new(),
                timestamp: Utc::now(),
                mode: "PAPER".into(),
                action: "CLOSE".into(),
                order_id: format!("PAPER-EXIT-{}", &cid[..8]),
                client_order_id: cid,
                ticker: pos.ticker.clone(),
                side: pos.side.clone(),
                book_side: book_side.into(),
                style: if use_taker { "TAKER" } else { "MAKER" }.into(),
                qty: pos.qty,
                price,
                notional_usd: pos.qty * price,
                leverage: pos.leverage,
                fee_usd: fee,
                ai_confidence: 0.0,
                ai_reason: String::new(),
                trigger_reason: reason.into(),
            })?;
            self.add_log(
                "TRADE",
                format!(
                    "[PAPER] CLOSE {} {:.2} {} @ ${:.4} ({:+.1} bps) | {} Net ${:+.4} | {}",
                    pos.side, closed.qty, pos.ticker, price, closed.move_bps, closed.result, closed.net_pnl_usd, reason
                ),
            );
            self.speak_trade_close(&pos.ticker, reason, closed.net_pnl_usd);
            return Ok(());
        }

        // DEMO / LIVE: Maker-First Exit when Prefer Maker Orders is enabled (saves 10 bps = 3.5x cheaper fees!)
        let kc = self.inner.read().unwrap().kalshi_client.clone();
        let tick = kalshi::parse_f64(tick_size).max(0.0001);
        let allow_maker_exit = cfg.prefer_maker_orders && !reason.contains("Kill Switch");
        if allow_maker_exit {
            let maker_px = {
                let g = self.inner.read().unwrap();
                let ob_px = g
                    .active_book
                    .as_ref()
                    .filter(|b| b.ticker.eq_ignore_ascii_case(&pos.ticker))
                    .map(|b| if book_side == "ask" { b.best_ask } else { b.best_bid })
                    .unwrap_or(0.0);
                if ob_px > 0.0 {
                    kalshi::snap_tick(ob_px, tick_size)
                } else if book_side == "ask" {
                    kalshi::snap_tick(price + tick, tick_size)
                } else {
                    kalshi::snap_tick((price - tick).max(tick), tick_size)
                }
            };
            let maker_cid = kalshi::new_client_order_id();
            let maker_req = CreateMarginOrderRequest {
                client_order_id: maker_cid.clone(),
                ticker: pos.ticker.clone(),
                side: book_side.into(),
                count: kalshi::format_count(pos.qty),
                price: kalshi::format_price_for_tick(maker_px, tick_size),
                time_in_force: "good_till_canceled".into(),
                self_trade_prevention_type: "taker_at_cross".into(),
                post_only: false,
                cancel_order_on_pause: true,
                reduce_only: true,
                expiration_time: Some((Utc::now() + chrono::Duration::seconds(30)).timestamp()),
                market_version: mkt.and_then(|m| if m.market_version > 0 { Some(m.market_version) } else { None }),
                subaccount: if cfg.use_subaccount > 0 { Some(cfg.use_subaccount) } else { None },
            };
            if let Ok(mresp) = kc.create_margin_order(&maker_req).await {
                let mut fqty = kalshi::parse_f64(&mresp.fill_count);
                let mut avg_px = {
                    let p = kalshi::parse_f64(&mresp.average_fill_price);
                    if p > 0.0 { p } else { maker_px }
                };
                let mut mfee = kalshi::parse_f64(&mresp.average_fee_paid) * fqty;

                // Poll fills for up to 6 seconds (12 x 500ms) to let the passive 2 bps Maker exit fill
                if fqty < pos.qty - 0.001 {
                    for _ in 0..12 {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        if let Ok(fills) = kc.get_margin_fills(&pos.ticker, 15).await {
                            let matching: Vec<_> = fills
                                .into_iter()
                                .filter(|f| f.order_id == mresp.order_id)
                                .collect();
                            let sum_q: f64 = matching.iter().map(|f| kalshi::parse_f64(&f.count)).sum();
                            if sum_q > 0.0 {
                                let sum_notional: f64 = matching
                                    .iter()
                                    .map(|f| kalshi::parse_f64(&f.count) * kalshi::parse_f64(&f.price))
                                    .sum();
                                fqty = sum_q;
                                avg_px = sum_notional / sum_q;
                                mfee = matching.iter().map(|f| kalshi::parse_f64(&f.fee)).sum();
                                if fqty >= pos.qty - 0.001 {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = kc.cancel_margin_order(&mresp.order_id).await;
                }

                if fqty >= pos.qty - 0.001 {
                    if mfee == 0.0 {
                        mfee = kalshi::estimate_perp_fee_usd(fqty, avg_px, maker_bps);
                    }
                    let closed = self.ledger.record_close(ExecutionRecord {
                        id: String::new(),
                        timestamp: Utc::now(),
                        mode: cfg.mode.as_str().into(),
                        action: "CLOSE".into(),
                        order_id: mresp.order_id,
                        client_order_id: maker_cid,
                        ticker: pos.ticker.clone(),
                        side: pos.side.clone(),
                        book_side: book_side.into(),
                        style: "MAKER".into(),
                        qty: fqty,
                        price: avg_px,
                        notional_usd: fqty * avg_px,
                        leverage: pos.leverage,
                        fee_usd: mfee,
                        ai_confidence: 0.0,
                        ai_reason: String::new(),
                        trigger_reason: format!("Maker exit ({})", reason),
                    })?;
                    self.add_log(
                        "TRADE",
                        format!(
                            "[{}] 🎯 MAKER CLOSE {} {:.2} {} @ ${:.4} ({:+.1} bps) | {} Net ${:+.4} | {}",
                            cfg.mode.as_str(),
                            pos.side,
                            closed.qty,
                            pos.ticker,
                            avg_px,
                            closed.move_bps,
                            closed.result,
                            closed.net_pnl_usd,
                            reason
                        ),
                    );
                    self.speak_trade_close(&pos.ticker, reason, closed.net_pnl_usd);
                    let _ = self.sync_margin_account().await;
                    return Ok(());
                }
            }
        }

        // Fallback: DEMO / LIVE reduce_only IOC exit with generous 15 bps / 5-tick slippage cushion
        let cushion = (tick * 5.0).max(price * 0.0015);
        let limit_px = if book_side == "ask" {
            kalshi::snap_tick((price - cushion).max(tick), tick_size)
        } else {
            kalshi::snap_tick(price + cushion, tick_size)
        };

        let req = CreateMarginOrderRequest {
            client_order_id: cid.clone(),
            ticker: pos.ticker.clone(),
            side: book_side.into(),
            count: kalshi::format_count(pos.qty),
            price: kalshi::format_price_for_tick(limit_px, tick_size),
            time_in_force: "immediate_or_cancel".into(),
            self_trade_prevention_type: "taker_at_cross".into(),
            post_only: false,
            cancel_order_on_pause: true,
            reduce_only: true,
            expiration_time: None,
            market_version: mkt.and_then(|m| if m.market_version > 0 { Some(m.market_version) } else { None }),
            subaccount: if cfg.use_subaccount > 0 { Some(cfg.use_subaccount) } else { None },
        };

        let resp = match kc.create_margin_order(&req).await {
            Ok(r) => r,
            Err(err) => {
                // Reconcile if already closed/liquidated externally on Kalshi
                if let Ok(live_pos) = kc.get_margin_positions(&pos.ticker).await {
                    let live_qty: f64 = live_pos
                        .iter()
                        .filter(|p| p.market_ticker.eq_ignore_ascii_case(&pos.ticker))
                        .map(|p| kalshi::parse_f64(&p.position).abs())
                        .sum();
                    if live_qty < 0.0001 {
                        let _ = self.ledger.record_close(ExecutionRecord {
                            id: String::new(),
                            timestamp: Utc::now(),
                            mode: cfg.mode.as_str().into(),
                            action: "CLOSE".into(),
                            order_id: format!("SYNC-FLAT-{}", &cid[..8]),
                            client_order_id: cid,
                            ticker: pos.ticker.clone(),
                            side: pos.side.clone(),
                            book_side: book_side.into(),
                            style: "SYNC".into(),
                            qty: pos.qty,
                            price,
                            notional_usd: pos.qty * price,
                            leverage: pos.leverage,
                            fee_usd: 0.0,
                            ai_confidence: 0.0,
                            ai_reason: String::new(),
                            trigger_reason: format!("Reconciled: already flat on Kalshi ({})", reason),
                        });
                        self.add_log("WARN", format!("{} was already flat on Kalshi — reconciled ledger.", pos.ticker));
                        return Ok(());
                    }
                }
                return Err(anyhow!("kalshi perps exit order failed: {}", err));
            }
        };

        let filled_qty = kalshi::parse_f64(&resp.fill_count);
        if filled_qty <= 0.0 {
            return Err(anyhow!("perps IOC exit unfilled at ${:.4} (retrying in 200ms)", limit_px));
        }
        let fill_px = {
            let p = kalshi::parse_f64(&resp.average_fill_price);
            if p > 0.0 { p } else { price }
        };
        let mut total_fee = kalshi::parse_f64(&resp.average_fee_paid) * filled_qty;
        if total_fee == 0.0 {
            total_fee = kalshi::estimate_perp_fee_usd(filled_qty, fill_px, taker_bps);
        }
        let closed = self.ledger.record_close(ExecutionRecord {
            id: String::new(),
            timestamp: Utc::now(),
            mode: cfg.mode.as_str().into(),
            action: "CLOSE".into(),
            order_id: resp.order_id,
            client_order_id: resp.client_order_id,
            ticker: pos.ticker.clone(),
            side: pos.side.clone(),
            book_side: book_side.into(),
            style: "TAKER".into(),
            qty: filled_qty,
            price: fill_px,
            notional_usd: filled_qty * fill_px,
            leverage: pos.leverage,
            fee_usd: total_fee,
            ai_confidence: 0.0,
            ai_reason: String::new(),
            trigger_reason: reason.into(),
        })?;
        self.add_log(
            "TRADE",
            format!(
                "[{}] CLOSE {} {:.2} {} @ ${:.4} ({:+.1} bps) | {} Net ${:+.4} | {}",
                cfg.mode.as_str(),
                pos.side,
                closed.qty,
                pos.ticker,
                fill_px,
                closed.move_bps,
                closed.result,
                closed.net_pnl_usd,
                reason
            ),
        );
        self.speak_trade_close(&pos.ticker, reason, closed.net_pnl_usd);
        Ok(())
    }

    /// Places a resting reduce_only post_only Maker Take-Profit limit order (2 bps fee instead of 12 bps!).
    async fn place_maker_tp_order(&self, cfg: &Config, mkt: Option<&PerpMarket>, pos: &OpenPosition) {
        self.cancel_maker_tp_order(cfg, &pos.ticker).await;

        let tick_size = mkt
            .map(|m| if m.tick_size.is_empty() { "0.0001" } else { m.tick_size.as_str() })
            .unwrap_or("0.0001");
        let raw_tp = if pos.side == "LONG" {
            pos.entry_price * (1.0 + cfg.take_profit_bps / 10_000.0)
        } else {
            pos.entry_price * (1.0 - cfg.take_profit_bps / 10_000.0)
        };
        let tp_px = kalshi::snap_tick(raw_tp, tick_size);
        let book_side = if pos.side == "SHORT" { "bid" } else { "ask" };
        let cid = kalshi::new_client_order_id();
        let tkr_key = pos.ticker.to_uppercase();

        if cfg.mode == TradingMode::Paper {
            let tp = RestingTPOrder {
                order_id: format!("PAPER-TP-{}", &cid[..8]),
                client_order_id: cid,
                mode: "PAPER".into(),
                ticker: pos.ticker.clone(),
                side: pos.side.clone(),
                book_side: book_side.into(),
                qty: pos.qty,
                price: tp_px,
            };
            self.inner.write().unwrap().tp_orders.insert(tkr_key, tp);
            self.add_log(
                "TRADE",
                format!(
                    "[PAPER] 📌 Resting MAKER TP (2 bps) {} {:.2} {} @ ${:.4} (+{:.0} bps)",
                    pos.side, pos.qty, pos.ticker, tp_px, cfg.take_profit_bps
                ),
            );
            return;
        }

        let kc = self.inner.read().unwrap().kalshi_client.clone();
        // Note: Kalshi /margin/orders rejects post_only=true combined with reduce_only=true with `invalid_order`.
        // Because tp_px is placed strictly outside the spread (+take_profit_bps away), a GTC reduce_only
        // limit order rests passively on the book and fills as a 2 bps MAKER order!
        let req = CreateMarginOrderRequest {
            client_order_id: cid.clone(),
            ticker: pos.ticker.clone(),
            side: book_side.into(),
            count: kalshi::format_count(pos.qty),
            price: kalshi::format_price_for_tick(tp_px, tick_size),
            time_in_force: "good_till_canceled".into(),
            self_trade_prevention_type: "taker_at_cross".into(),
            post_only: false,
            cancel_order_on_pause: true,
            reduce_only: true,
            expiration_time: Some({
                let tp_ttl_secs = if cfg.max_hold_seconds == 0 {
                    86_400
                } else {
                    (cfg.max_hold_seconds.max(60) as i64) * 2
                };
                (Utc::now() + chrono::Duration::seconds(tp_ttl_secs)).timestamp()
            }),
            market_version: mkt.and_then(|m| if m.market_version > 0 { Some(m.market_version) } else { None }),
            subaccount: if cfg.use_subaccount > 0 { Some(cfg.use_subaccount) } else { None },
        };

        match kc.create_margin_order(&req).await {
            Ok(resp) => {
                let tp = RestingTPOrder {
                    order_id: resp.order_id.clone(),
                    client_order_id: resp.client_order_id,
                    mode: cfg.mode.as_str().into(),
                    ticker: pos.ticker.clone(),
                    side: pos.side.clone(),
                    book_side: book_side.into(),
                    qty: pos.qty,
                    price: tp_px,
                };
                self.inner.write().unwrap().tp_orders.insert(tkr_key, tp);
                self.add_log(
                    "TRADE",
                    format!(
                        "[{}] 📌 Resting MAKER TP (2 bps) {} {:.2} {} @ ${:.4} (+{:.0} bps)",
                        cfg.mode.as_str(),
                        pos.side,
                        pos.qty,
                        pos.ticker,
                        tp_px,
                        cfg.take_profit_bps
                    ),
                );
            }
            Err(e) => {
                self.add_log(
                    "WARN",
                    format!("Could not post Maker TP on {} (will use regular exit): {}", pos.ticker, e),
                );
            }
        }
    }

    async fn cancel_maker_tp_order(&self, cfg: &Config, ticker: &str) {
        let existing = {
            self.inner
                .write()
                .unwrap()
                .tp_orders
                .remove(&ticker.to_uppercase())
        };
        if let Some(tp) = existing {
            if cfg.mode != TradingMode::Paper && !tp.order_id.starts_with("PAPER-") {
                let kc = self.inner.read().unwrap().kalshi_client.clone();
                let _ = kc.cancel_margin_order(&tp.order_id).await;
            }
        }
    }

    /// Continuously reconciles BOTH resting Maker entries and resting Maker Take-Profit orders (1s live polling!).
    async fn reconcile_pending_orders(&self, cfg: &Config, ob: &Orderbook, maker_bps: f64) {
        let now = Utc::now();
        let (orders, tp_order, should_poll_fills, kc, active_mkt) = {
            let mut g = self.inner.write().unwrap();
            let ords: Vec<PendingOrder> = g.pending_orders.values().cloned().collect();
            let tp = g.tp_orders.get(&ob.ticker.to_uppercase()).cloned();
            let poll_due = g
                .last_fill_poll
                .map(|t| t.elapsed() >= Duration::from_secs(1))
                .unwrap_or(true);
            let need_live_poll = cfg.mode != TradingMode::Paper && (!ords.is_empty() || tp.is_some()) && poll_due;
            if need_live_poll {
                g.last_fill_poll = Some(Instant::now());
            }
            (ords, tp, need_live_poll, g.kalshi_client.clone(), g.active_market.clone())
        };

        // 1. Check resting Maker Take-Profit order first (PAPER instant check or LIVE 1s fill poll)
        if let Some(tp) = tp_order {
            if tp.mode == "PAPER" {
                let tp_hit = (tp.side == "LONG" && ob.best_bid > 0.0 && ob.best_bid >= tp.price)
                    || (tp.side == "SHORT" && ob.best_ask > 0.0 && ob.best_ask <= tp.price);
                if tp_hit {
                    self.inner.write().unwrap().tp_orders.remove(&tp.ticker.to_uppercase());
                    let fee = kalshi::estimate_perp_fee_usd(tp.qty, tp.price, maker_bps);
                    if let Ok(closed) = self.ledger.record_close(ExecutionRecord {
                        id: String::new(),
                        timestamp: now,
                        mode: "PAPER".into(),
                        action: "CLOSE".into(),
                        order_id: tp.order_id.clone(),
                        client_order_id: tp.client_order_id.clone(),
                        ticker: tp.ticker.clone(),
                        side: tp.side.clone(),
                        book_side: tp.book_side.clone(),
                        style: "MAKER".into(),
                        qty: tp.qty,
                        price: tp.price,
                        notional_usd: tp.qty * tp.price,
                        leverage: 1.0,
                        fee_usd: fee,
                        ai_confidence: 0.0,
                        ai_reason: String::new(),
                        trigger_reason: format!("Maker TP hit (2 bps fee, +${:.4} net)", 0.0),
                    }) {
                        self.add_log(
                            "TRADE",
                            format!(
                                "[PAPER] 🎯 MAKER TP WIN {} {:.2} {} @ ${:.4} ({:+.1} bps | 2bps fee | Net ${:+.4})",
                                closed.side, closed.qty, closed.ticker, tp.price, closed.move_bps, closed.net_pnl_usd
                            ),
                        );
                        self.speak_trade_close(&closed.ticker, "Maker TP hit", closed.net_pnl_usd);
                    }
                }
            } else if should_poll_fills {
                if let Ok(fills) = kc.get_margin_fills(&tp.ticker, 15).await {
                    let matching: Vec<_> = fills.into_iter().filter(|f| f.order_id == tp.order_id).collect();
                    let total_fqty: f64 = matching.iter().map(|f| kalshi::parse_f64(&f.count)).sum();
                    if total_fqty > 0.0 {
                        let total_notional: f64 = matching
                            .iter()
                            .map(|f| kalshi::parse_f64(&f.count) * kalshi::parse_f64(&f.price))
                            .sum();
                        let avg_px = if total_fqty > 0.0 { total_notional / total_fqty } else { tp.price };
                        let total_fee: f64 = matching.iter().map(|f| kalshi::parse_f64(&f.fee)).sum();
                        let fee = if total_fee > 0.0 {
                            total_fee
                        } else {
                            kalshi::estimate_perp_fee_usd(total_fqty, avg_px, maker_bps)
                        };
                        if total_fqty >= tp.qty - 0.001 {
                            self.inner.write().unwrap().tp_orders.remove(&tp.ticker.to_uppercase());
                        }
                        if let Ok(closed) = self.ledger.record_close(ExecutionRecord {
                            id: String::new(),
                            timestamp: now,
                            mode: cfg.mode.as_str().into(),
                            action: "CLOSE".into(),
                            order_id: tp.order_id.clone(),
                            client_order_id: tp.client_order_id.clone(),
                            ticker: tp.ticker.clone(),
                            side: tp.side.clone(),
                            book_side: tp.book_side.clone(),
                            style: "MAKER".into(),
                            qty: total_fqty,
                            price: avg_px,
                            notional_usd: total_fqty * avg_px,
                            leverage: 1.0,
                            fee_usd: fee,
                            ai_confidence: 0.0,
                            ai_reason: String::new(),
                            trigger_reason: "Maker Take-Profit filled (2 bps fee)".into(),
                        }) {
                            self.add_log(
                                "TRADE",
                                format!(
                                    "[{}] 🎯 MAKER TP FILLED {} {:.2} {} @ ${:.4} ({:+.1} bps | fee ${:.4} | Net ${:+.4})",
                                    cfg.mode.as_str(),
                                    closed.side,
                                    closed.qty,
                                    closed.ticker,
                                    avg_px,
                                    closed.move_bps,
                                    closed.total_fees_usd,
                                    closed.net_pnl_usd
                                ),
                            );
                            self.speak_trade_close(&closed.ticker, "Maker TP filled", closed.net_pnl_usd);
                        }
                    }
                }
            }
        }

        if orders.is_empty() {
            return;
        }

        // 2. Check resting Maker entry orders (PAPER instant check or LIVE 1s fill poll + TTL expiry)
        let live_fills = if should_poll_fills {
            kc.get_margin_fills(&ob.ticker, 15).await.ok()
        } else {
            None
        };

        for po in orders {
            if !po.ticker.eq_ignore_ascii_case(&ob.ticker) {
                continue;
            }
            if po.mode == "PAPER" {
                let filled = (po.side == "LONG" && ob.best_ask > 0.0 && ob.best_ask <= po.price)
                    || (po.side == "SHORT" && ob.best_bid > 0.0 && ob.best_bid >= po.price);
                if filled {
                    let fee = kalshi::estimate_perp_fee_usd(po.qty, po.price, maker_bps);
                    if let Ok(opened) = self.ledger.record_open(ExecutionRecord {
                        id: String::new(),
                        timestamp: now,
                        mode: po.mode.clone(),
                        action: "OPEN".into(),
                        order_id: po.order_id.clone(),
                        client_order_id: po.client_order_id.clone(),
                        ticker: po.ticker.clone(),
                        side: po.side.clone(),
                        book_side: po.book_side.clone(),
                        style: "MAKER".into(),
                        qty: po.qty,
                        price: po.price,
                        notional_usd: po.qty * po.price,
                        leverage: po.leverage,
                        fee_usd: fee,
                        ai_confidence: po.ai_confidence,
                        ai_reason: po.ai_reason.clone(),
                        trigger_reason: po.trigger_reason.clone(),
                    }) {
                        self.inner.write().unwrap().pending_orders.remove(&po.order_id);
                        self.add_log("TRADE", format!("[PAPER] MAKER FILLED (2 bps) {} {:.2} {} @ ${:.4}", po.side, po.qty, po.ticker, po.price));
                        self.speak_trade_open(&po.side, &po.ticker, true, &format!("{} {}", po.ai_reason, po.trigger_reason));
                        self.place_maker_tp_order(cfg, active_mkt.as_ref(), &opened).await;
                    }
                } else if now > po.expires_at {
                    self.inner.write().unwrap().pending_orders.remove(&po.order_id);
                    self.add_log("INFO", format!("[PAPER] Maker order {} expired unfilled", po.order_id));
                }
                continue;
            }

            // LIVE / DEMO: check 1s live fills FIRST (instant detection, no 8-12s blind spot!)
            let expired = now > po.expires_at;
            let fills_to_check = if expired {
                let _ = kc.cancel_margin_order(&po.order_id).await;
                self.inner.write().unwrap().pending_orders.remove(&po.order_id);
                kc.get_margin_fills(&po.ticker, 15).await.ok()
            } else {
                live_fills.clone()
            };

            if let Some(fills) = fills_to_check {
                let matching: Vec<_> = fills.into_iter().filter(|f| f.order_id == po.order_id).collect();
                let total_fqty: f64 = matching.iter().map(|f| kalshi::parse_f64(&f.count)).sum();
                if total_fqty > 0.0 {
                    let total_notional: f64 = matching
                        .iter()
                        .map(|f| kalshi::parse_f64(&f.count) * kalshi::parse_f64(&f.price))
                        .sum();
                    let avg_px = if total_fqty > 0.0 { total_notional / total_fqty } else { po.price };
                    let total_fee: f64 = matching.iter().map(|f| kalshi::parse_f64(&f.fee)).sum();
                    let fee = if total_fee > 0.0 {
                        total_fee
                    } else {
                        kalshi::estimate_perp_fee_usd(total_fqty, avg_px, maker_bps)
                    };
                    self.inner.write().unwrap().pending_orders.remove(&po.order_id);
                    if !expired && total_fqty < po.qty - 0.001 {
                        let _ = kc.cancel_margin_order(&po.order_id).await;
                    }
                    if let Ok(opened) = self.ledger.record_open(ExecutionRecord {
                        id: String::new(),
                        timestamp: now,
                        mode: cfg.mode.as_str().into(),
                        action: "OPEN".into(),
                        order_id: po.order_id.clone(),
                        client_order_id: po.client_order_id.clone(),
                        ticker: po.ticker.clone(),
                        side: po.side.clone(),
                        book_side: po.book_side.clone(),
                        style: "MAKER".into(),
                        qty: total_fqty,
                        price: avg_px,
                        notional_usd: total_fqty * avg_px,
                        leverage: po.leverage,
                        fee_usd: fee,
                        ai_confidence: po.ai_confidence,
                        ai_reason: po.ai_reason.clone(),
                        trigger_reason: po.trigger_reason.clone(),
                    }) {
                        self.add_log(
                            "TRADE",
                            format!(
                                "[{}] MAKER FILLED (2 bps) {} {:.2} {} @ ${:.4} (fee ${:.4})",
                                cfg.mode.as_str(),
                                po.side,
                                total_fqty,
                                po.ticker,
                                avg_px,
                                fee
                            ),
                        );
                        self.speak_trade_open(&po.side, &po.ticker, true, &format!("{} {}", po.ai_reason, po.trigger_reason));
                        self.place_maker_tp_order(cfg, active_mkt.as_ref(), &opened).await;
                    }
                } else if expired {
                    self.add_log("INFO", format!("[{}] Maker order {} expired unfilled", cfg.mode.as_str(), po.order_id));
                    let _ = self.sync_margin_account().await;
                }
            }
        }
    }

    async fn run_multi_instrument_scan_tick(&self) {
        let running = self.inner.read().unwrap().running;
        if !running {
            return;
        }
        let cfg = self.cfg_store.get();
        let others: Vec<String> = cfg
            .enabled_instruments
            .iter()
            .filter(|t| !t.eq_ignore_ascii_case(&cfg.active_ticker))
            .cloned()
            .collect();
        if others.is_empty() {
            return;
        }

        let (ticker, kc, mkt_opt) = {
            let mut g = self.inner.write().unwrap();
            let idx = g.bg_scan_idx % others.len();
            g.bg_scan_idx = g.bg_scan_idx.wrapping_add(1);
            let tkr = others[idx].clone();
            let mkt = g
                .all_markets
                .iter()
                .find(|m| m.ticker.eq_ignore_ascii_case(&tkr))
                .cloned();
            (tkr, g.kalshi_client.clone(), mkt)
        };
        let Some(mkt) = mkt_opt else {
            return;
        };

        let ob = match kc.get_perp_orderbook(&ticker, 5).await {
            Ok(b) if b.best_bid > 0.0 && b.best_ask > 0.0 => b,
            _ => return,
        };
        let trades = kc.get_perp_trades(&ticker, 15).await.unwrap_or_default();

        let (maker_bps, taker_bps) = self.fee_rates_bps(&cfg, &ticker);
        // Poll any resting Maker entry or Maker TP orders on this background ticker
        self.reconcile_pending_orders(&cfg, &ob, maker_bps).await;
        let snap = {
            let mut g = self.inner.write().unwrap();
            let tkr_key = ticker.to_uppercase();
            let htf_opt = g.htf_ranges.get(&tkr_key).copied();
            let htf_trend_opt = g.htf_trends.get(&tkr_key).copied();
            let tr = g
                .bg_trackers
                .entry(tkr_key)
                .or_insert_with(|| MicrostructureTracker::new(300));
            if let Some((rh, rl)) = htf_opt {
                tr.set_htf_range(&ticker, rh, rl);
            }
            if let Some(tbps) = htf_trend_opt {
                tr.set_htf_trend(&ticker, tbps);
            }
            tr.update(&mkt, &ob, &trades, maker_bps, taker_bps)
        };

        // Skip entry if we already have an open position or pending order on this ticker
        if self.ledger.get_position(cfg.mode.as_str(), &ticker).is_some()
            || self.has_pending_order_for(&ticker)
        {
            return;
        }

        let qsig = strategy::evaluate_entry(&cfg, &mkt, &snap, maker_bps, taker_bps);
        if qsig.setup_triggered && (qsig.action == "LONG" || qsig.action == "SHORT") {
            let style = if cfg.prefer_maker_orders {
                qsig.entry_style.as_str()
            } else {
                "TAKER"
            };
            if let Err(e) = self
                .execute_entry(
                    &cfg,
                    &mkt,
                    &ob,
                    &qsig.action,
                    style,
                    qsig.target_price,
                    0.0,
                    qsig.score.abs(),
                    &qsig.reason,
                    &format!("Multi-Scanner ({})", qsig.reason),
                )
                .await
            {
                self.add_log("WARN", format!("[{}] Multi-Scanner skipped: {}", ticker, e));
            }
            self.publish_snapshot();
        }
    }

    fn fee_rates_bps(&self, cfg: &Config, ticker: &str) -> (f64, f64) {
        let g = self.inner.read().unwrap();
        let t = ticker.to_uppercase();
        let m = g.maker_fees_by_ticker.get(&t).copied().unwrap_or(cfg.default_maker_fee_bps);
        let tk = g.taker_fees_by_ticker.get(&t).copied().unwrap_or(cfg.default_taker_fee_bps);
        (m, tk)
    }

    fn has_pending_order_for(&self, ticker: &str) -> bool {
        self.inner
            .read()
            .unwrap()
            .pending_orders
            .values()
            .any(|p| p.ticker.eq_ignore_ascii_case(ticker))
    }

    fn has_resting_tp_for(&self, ticker: &str) -> bool {
        self.inner
            .read()
            .unwrap()
            .tp_orders
            .contains_key(&ticker.to_uppercase())
    }

    fn set_pipeline_note(&self, note: String) {
        self.inner.write().unwrap().pipeline_note = note;
    }

    fn current_stats(&self, cfg: &Config) -> PerformanceStats {
        let g = self.inner.read().unwrap();
        let (lc, le) = if g.live_balance_ready && cfg.mode != TradingMode::Paper {
            (Some(g.live_cash_usd), Some(g.live_equity_usd))
        } else {
            (None, None)
        };
        drop(g);
        self.ledger
            .stats(cfg.mode.as_str(), cfg.starting_bankroll_usd, lc, le)
    }
}

fn build_kalshi_client(cfg: &Config) -> (KalshiClient, bool, String) {
    let mut signer = None;
    let mut algo = String::new();
    if !cfg.kalshi_api_key_id.trim().is_empty() {
        if let Ok(pem) = cfg.resolve_private_key_pem() {
            if let Ok(s) = Signer::from_pem(&cfg.kalshi_api_key_id, &pem) {
                algo = s.algorithm.as_str().to_string();
                signer = Some(s);
            }
        }
    }
    let ok = signer.is_some();
    (KalshiClient::new(cfg.effective_base_url(), signer), ok, algo)
}
