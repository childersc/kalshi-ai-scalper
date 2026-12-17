use crate::engine::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

static ACTIVE_TV_PORT: AtomicU16 = AtomicU16::new(18421);

pub fn active_port() -> u16 {
    ACTIVE_TV_PORT.load(Ordering::Relaxed)
}

pub fn open_tv_window() {
    let url = format!("http://127.0.0.1:{}", active_port());
    #[cfg(target_os = "windows")]
    {
        let edge = std::process::Command::new("msedge")
            .args([&format!("--app={}", url), "--window-size=1280,780"])
            .spawn();
        if edge.is_ok() {
            return;
        }
        let chrome = std::process::Command::new("chrome")
            .args([&format!("--app={}", url), "--window-size=1280,780"])
            .spawn();
        if chrome.is_ok() {
            return;
        }
    }
    let _ = open::that(url);
}

#[derive(Serialize, Deserialize, Clone)]
struct HistCandleDto {
    time: i64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

#[derive(Serialize)]
struct ChartTickDto {
    t: f64,
    p: f64,
}

#[derive(Serialize)]
struct ActivePosDto {
    side: String,
    qty: f64,
    entry_price: f64,
    tp_price: f64,
    sl_price: f64,
    opened_at: i64,
    unrealized_bps: f64,
    unrealized_pnl_usd: f64,
    be_armed: bool,
}

#[derive(Serialize)]
struct PendingDto {
    side: String,
    price: f64,
}

#[derive(Serialize)]
struct ClosedTradeDto {
    side: String,
    entry_price: f64,
    exit_price: f64,
    opened_at: i64,
    closed_at: i64,
    move_bps: f64,
    net_pnl_usd: f64,
}

#[derive(Serialize)]
struct SetupDto {
    direction: String,
    confidence: f64,
}

#[derive(Serialize)]
struct ChartPayload {
    ticker: String,
    short_symbol: String,
    title: String,
    leverage: f64,
    hist_candles: Vec<HistCandleDto>,
    ticks: Vec<ChartTickDto>,
    active_pos: Option<ActivePosDto>,
    pending: Option<PendingDto>,
    closed_trades: Vec<ClosedTradeDto>,
    setup: Option<SetupDto>,
    is_ranging: bool,
    range_high: f64,
    range_low: f64,
    range_pos_pct: f64,
}

fn short_sym(ticker: &str) -> String {
    let mut s = ticker.trim().to_uppercase();
    if let Some(st) = s.strip_prefix("KX") {
        s = st.to_string();
    }
    if let Some(st) = s.strip_suffix("-PERP") {
        s = st.to_string();
    } else if let Some(st) = s.strip_suffix("PERP") {
        s = st.to_string();
    }
    s.trim_matches('-').to_string()
}

type CandleCache = Arc<Mutex<HashMap<String, (Instant, Vec<HistCandleDto>)>>>;

fn kline_interval_for_tf(tf_secs: i64) -> &'static str {
    if tf_secs >= 604_800 {
        "1w"
    } else if tf_secs >= 86_400 {
        "1d"
    } else if tf_secs >= 3_600 {
        "1h"
    } else if tf_secs >= 900 {
        "15m"
    } else if tf_secs >= 300 {
        "5m"
    } else {
        "1m"
    }
}

fn target_candles_for_interval(interval: &str) -> usize {
    match interval {
        "1w" => 200,   // ~4 years
        "1d" => 365,   // 1 year
        "1h" => 720,   // 30 full days
        "15m" => 2880, // 30 full days
        "5m" => 8640,  // 30 full days
        _ => 2880,     // 2 full days of 1m (ultra-fast; 5m/15m/1h hold full 30 days)
    }
}

fn cache_file_path(sym: &str, interval: &str) -> PathBuf {
    PathBuf::from("data")
        .join("chart_cache")
        .join(format!("{}_{}.json", sym.to_uppercase(), interval))
}

fn load_disk_cache(sym: &str, interval: &str) -> Option<Vec<HistCandleDto>> {
    let path = cache_file_path(sym, interval);
    let data = std::fs::read_to_string(path).ok()?;
    let candles: Vec<HistCandleDto> = serde_json::from_str(&data).ok()?;
    if candles.is_empty() {
        None
    } else {
        Some(candles)
    }
}

fn save_disk_cache(sym: &str, interval: &str, candles: &[HistCandleDto]) {
    if candles.is_empty() {
        return;
    }
    let path = cache_file_path(sym, interval);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(candles) {
        let _ = std::fs::write(path, json);
    }
}

async fn fetch_kline_page(
    http: &reqwest::Client,
    pair: &str,
    interval: &str,
    limit: usize,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
) -> Vec<HistCandleDto> {
    let mut query = format!("symbol={}&interval={}&limit={}", pair, interval, limit.min(1000));
    if let Some(s) = start_ms {
        query.push_str(&format!("&startTime={}", s));
    }
    if let Some(e) = end_ms {
        query.push_str(&format!("&endTime={}", e));
    }
    let urls = [
        format!("https://api.binance.us/api/v3/klines?{}", query),
        format!("https://api.binance.com/api/v3/klines?{}", query),
    ];

    for url in &urls {
        if let Ok(resp) = http.get(url).timeout(Duration::from_secs(4)).send().await {
            if resp.status().is_success() {
                if let Ok(rows) = resp.json::<Vec<Vec<serde_json::Value>>>().await {
                    let mut out = Vec::with_capacity(rows.len());
                    for r in rows {
                        if r.len() >= 5 {
                            let t_ms = r[0].as_i64().unwrap_or(0);
                            let open = r[1].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            let high = r[2].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            let low = r[3].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            let close = r[4].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            if t_ms > 0 && open > 0.0 && close > 0.0 {
                                out.push(HistCandleDto {
                                    time: t_ms / 1000,
                                    open,
                                    high,
                                    low,
                                    close,
                                });
                            }
                        }
                    }
                    if !out.is_empty() {
                        return out;
                    }
                }
            }
        }
    }
    Vec::new()
}

fn yahoo_symbol_for(sym: &str) -> String {
    match sym.to_uppercase().as_str() {
        "GOLD" | "XAU" | "XAUUSD" => "GC=F".to_string(),
        "SILVER" | "XAG" | "XAGUSD" => "SI=F".to_string(),
        "OIL" | "WTI" | "USOIL" | "CRUDE" | "CL" => "CL=F".to_string(),
        "BRENT" | "UKOIL" => "BZ=F".to_string(),
        "NATGAS" | "NG" => "NG=F".to_string(),
        "COPPER" | "HG" => "HG=F".to_string(),
        "PLATINUM" | "XPT" => "PL=F".to_string(),
        "US500" | "SP500" | "SPX" | "ES" => "ES=F".to_string(),
        "USTECH100" | "NAS100" | "NDX" | "NQ" => "NQ=F".to_string(),
        "US30" | "DJI" | "YM" => "YM=F".to_string(),
        "US2000" | "RUT" | "RTY" => "RTY=F".to_string(),
        "EURUSD" => "EURUSD=X".to_string(),
        "GBPUSD" => "GBPUSD=X".to_string(),
        "USDJPY" => "JPY=X".to_string(),
        "AUDUSD" => "AUDUSD=X".to_string(),
        "USDCAD" => "CAD=X".to_string(),
        other => other.to_string(), // Direct equity ticker (MU, NVDA, TSLA, AAPL, etc.)
    }
}

async fn fetch_yahoo_candles(
    http: &reqwest::Client,
    sym: &str,
    interval: &str,
) -> Vec<HistCandleDto> {
    let y_sym = yahoo_symbol_for(sym);
    let (y_int, y_range) = match interval {
        "1w" => ("1wk", "5y"),
        "1d" => ("1d", "1y"),
        "1h" => ("1h", "1mo"),
        "15m" => ("15m", "1mo"),
        "5m" => ("5m", "1mo"),
        _ => ("1m", "7d"),
    };
    let url = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{}?interval={}&range={}",
        y_sym, y_int, y_range
    );
    let Ok(resp) = http
        .get(&url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(v) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    let Some(res) = v
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|a| a.first())
    else {
        return Vec::new();
    };
    let Some(timestamps) = res.get("timestamp").and_then(|t| t.as_array()) else {
        return Vec::new();
    };
    let Some(quote) = res
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.as_array())
        .and_then(|a| a.first())
    else {
        return Vec::new();
    };
    let opens = quote.get("open").and_then(|x| x.as_array());
    let highs = quote.get("high").and_then(|x| x.as_array());
    let lows = quote.get("low").and_then(|x| x.as_array());
    let closes = quote.get("close").and_then(|x| x.as_array());
    let (Some(opens), Some(highs), Some(lows), Some(closes)) = (opens, highs, lows, closes) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(timestamps.len());
    for i in 0..timestamps.len() {
        let t = timestamps[i].as_i64().unwrap_or(0);
        let o = opens.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let h = highs.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let l = lows.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let c = closes.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        if t > 0 && o > 0.0 && c > 0.0 && h >= l && l > 0.0 {
            out.push(HistCandleDto {
                time: t,
                open: o,
                high: h,
                low: l,
                close: c,
            });
        }
    }
    out
}

fn merge_and_trim(
    mut base: Vec<HistCandleDto>,
    extra: Vec<HistCandleDto>,
    max_len: usize,
) -> Vec<HistCandleDto> {
    base.extend(extra);
    base.sort_by_key(|c| c.time);
    // Deduplicate by timestamp keeping the latest candle data
    let mut deduped: Vec<HistCandleDto> = Vec::with_capacity(base.len());
    for c in base {
        if let Some(last) = deduped.last_mut() {
            if last.time == c.time {
                *last = c;
                continue;
            }
        }
        deduped.push(c);
    }
    if deduped.len() > max_len {
        let drop_n = deduped.len() - max_len;
        deduped.drain(0..drop_n);
    }
    deduped
}

async fn fetch_historical_candles(
    http: &reqwest::Client,
    cache: &CandleCache,
    sym: &str,
    interval: &str,
) -> Vec<HistCandleDto> {
    let cache_key = format!("{}_{}", sym, interval);
    let target = target_candles_for_interval(interval);

    // 1. Check in-memory cache first
    let mut existing: Option<Vec<HistCandleDto>> = None;
    {
        let guard = cache.lock().await;
        if let Some((ts, candles)) = guard.get(&cache_key) {
            if ts.elapsed() < Duration::from_secs(60) && !candles.is_empty() {
                return candles.clone();
            }
            if !candles.is_empty() {
                existing = Some(candles.clone());
            }
        }
    }

    // 2. If not in memory yet, load persisted 30-day cache from disk!
    if existing.is_none() {
        existing = load_disk_cache(sym, interval);
    }

    let pair = format!("{}USDT", sym);

    // 3. If we already have cached history, only fetch the tiny incremental delta since last candle!
    if let Some(cached) = existing {
        if let Some(last_t) = cached.last().map(|c| c.time) {
            let mut delta =
                fetch_kline_page(http, &pair, interval, 1000, Some(last_t * 1000), None).await;
            if delta.is_empty() {
                delta = fetch_yahoo_candles(http, sym, interval).await;
            }
            let merged = if delta.is_empty() {
                cached
            } else {
                let m = merge_and_trim(cached, delta, target);
                save_disk_cache(sym, interval, &m);
                m
            };
            let mut guard = cache.lock().await;
            guard.insert(cache_key, (Instant::now(), merged.clone()));
            return merged;
        }
    }

    // 4. Cold start: paginate backwards up to 30 days on Binance, or fall back to Yahoo Finance for Metals/Indices/Equities/FX!
    let mut collected: Vec<HistCandleDto> = Vec::with_capacity(target);
    let mut end_ms: Option<i64> = None;
    let max_pages = ((target + 999) / 1000).clamp(1, 10);
    for _ in 0..max_pages {
        let page = fetch_kline_page(http, &pair, interval, 1000, None, end_ms).await;
        if page.is_empty() {
            break;
        }
        let earliest_t = page[0].time;
        collected = merge_and_trim(page, collected, target);
        if collected.len() >= target {
            break;
        }
        end_ms = Some((earliest_t - 1) * 1000);
    }

    if collected.is_empty() {
        let y_candles = fetch_yahoo_candles(http, sym, interval).await;
        if !y_candles.is_empty() {
            collected = merge_and_trim(y_candles, Vec::new(), target);
        }
    }

    if !collected.is_empty() {
        save_disk_cache(sym, interval, &collected);
    }
    let mut guard = cache.lock().await;
    guard.insert(cache_key, (Instant::now(), collected.clone()));
    collected
}

async fn build_payload(
    engine: &Engine,
    http: &reqwest::Client,
    cache: &CandleCache,
    tf_secs: i64,
) -> ChartPayload {
    let snap = engine.snapshot();
    let ticker = snap.config.active_ticker.clone();
    let short_symbol = short_sym(&ticker);
    let (title, leverage) = snap
        .active_market
        .as_ref()
        .map(|m| (m.title.clone(), m.leverage_estimate))
        .unwrap_or_else(|| (ticker.clone(), 1.0));

    let interval = kline_interval_for_tf(tf_secs);
    let mut hist_candles = fetch_historical_candles(http, cache, &short_symbol, interval).await;

    let ticks: Vec<ChartTickDto> = snap
        .price_history
        .iter()
        .filter(|t| t.mid > 0.0)
        .map(|t| ChartTickDto {
            t: t.ts_sec,
            p: t.mid,
        })
        .collect();

    // Auto-scale historical spot candles to match Kalshi's exact perp contract multiplier
    // using a CONSTANT power-of-10 factor (e.g. 0.001 for 1/1000th contracts) so historical
    // candles and 45m RANGE TOP/BOT lines NEVER wobble when live ticks move!
    let live_ref = ticks
        .last()
        .map(|t| t.p)
        .or_else(|| snap.active_market.as_ref().map(|m| m.bid_f64()))
        .unwrap_or(0.0);
    if live_ref > 0.0 {
        if let Some(last_h) = hist_candles.last() {
            if last_h.close > 0.0 {
                let raw_ratio = live_ref / last_h.close;
                let pow10 = 10.0_f64.powf(raw_ratio.log10().round());
                let ratio = if (raw_ratio / pow10 - 1.0).abs() < 0.25 {
                    pow10
                } else {
                    raw_ratio
                };
                if (ratio - 1.0).abs() > 0.02 {
                    for c in &mut hist_candles {
                        c.open *= ratio;
                        c.high *= ratio;
                        c.low *= ratio;
                        c.close *= ratio;
                    }
                }
            }
        }
    }

    // Compute Higher-Timeframe (45-minute) range from scaled 1m candles and feed into the bot's strategy!
    if hist_candles.len() >= 15 {
        let start = hist_candles.len().saturating_sub(45);
        let mut htf_high = 0.0_f64;
        let mut htf_low = f64::INFINITY;
        for c in &hist_candles[start..] {
            if c.high > htf_high {
                htf_high = c.high;
            }
            if c.low > 0.0 && c.low < htf_low {
                htf_low = c.low;
            }
        }
        if htf_high > htf_low && htf_low.is_finite() {
            engine.update_htf_range(&ticker, htf_high, htf_low);
        }

        // Compute Higher-Timeframe (5m EMA-9 vs EMA-21 equivalent: 1m EMA-45 vs EMA-105) trend
        // so AutoTrend strictly follows the real 5m trend and blocks counter-trend entries!
        let mut ema_fast = hist_candles[0].close;
        let mut ema_slow = hist_candles[0].close;
        let af = 2.0 / 46.0;
        let aslow = 2.0 / 106.0;
        for c in &hist_candles[1..] {
            if c.close > 0.0 {
                ema_fast = af * c.close + (1.0 - af) * ema_fast;
                ema_slow = aslow * c.close + (1.0 - aslow) * ema_slow;
            }
        }
        let last_close = hist_candles.last().map(|c| c.close).unwrap_or(0.0);
        if ema_slow > 0.0 && last_close > 0.0 {
            let price_vs_slow = ((last_close - ema_slow) / ema_slow) * 10_000.0;
            let fast_vs_slow = ((ema_fast - ema_slow) / ema_slow) * 10_000.0;
            // Average price-vs-EMA21 and EMA9-vs-EMA21 for clean, lag-resistant trend direction
            let htf_trend_bps = 0.6 * price_vs_slow + 0.4 * fast_vs_slow;
            engine.update_htf_trend(&ticker, htf_trend_bps);
        }
    }

    let active_pos = snap
        .open_positions
        .iter()
        .find(|p| p.ticker.eq_ignore_ascii_case(&ticker))
        .map(|pos| {
            let is_long = pos.side.eq_ignore_ascii_case("LONG");
            let tp_price = if is_long {
                pos.entry_price * (1.0 + snap.config.take_profit_bps / 10_000.0)
            } else {
                pos.entry_price * (1.0 - snap.config.take_profit_bps / 10_000.0)
            };
            let be_arm_bps = snap.config.take_profit_bps * 0.70;
            let be_armed = be_arm_bps > 0.0 && pos.best_favorable_bps >= be_arm_bps;
            let be_floor_bps = (snap.config.default_maker_fee_bps
                + snap.config.default_taker_fee_bps
                + 2.0)
                .min(snap.config.take_profit_bps * 0.45);
            let sl_price = if be_armed {
                if is_long {
                    pos.entry_price * (1.0 + be_floor_bps / 10_000.0)
                } else {
                    pos.entry_price * (1.0 - be_floor_bps / 10_000.0)
                }
            } else if is_long {
                pos.entry_price * (1.0 - snap.config.stop_loss_bps / 10_000.0)
            } else {
                pos.entry_price * (1.0 + snap.config.stop_loss_bps / 10_000.0)
            };
            ActivePosDto {
                side: pos.side.clone(),
                qty: pos.qty,
                entry_price: pos.entry_price,
                tp_price,
                sl_price,
                opened_at: pos.opened_at.timestamp(),
                unrealized_bps: pos.unrealized_bps,
                unrealized_pnl_usd: pos.unrealized_pnl_usd,
                be_armed,
            }
        });

    let pending = snap
        .pending_orders
        .iter()
        .find(|o| o.ticker.eq_ignore_ascii_case(&ticker))
        .map(|o| PendingDto {
            side: o.side.clone(),
            price: o.price,
        });

    let closed_trades: Vec<ClosedTradeDto> = snap
        .recent_closed_trades
        .iter()
        .filter(|tr| tr.ticker.eq_ignore_ascii_case(&ticker))
        .take(40)
        .map(|tr| ClosedTradeDto {
            side: tr.side.clone(),
            entry_price: tr.entry_price,
            exit_price: tr.exit_price,
            opened_at: tr.opened_at.timestamp(),
            closed_at: tr.closed_at.timestamp(),
            move_bps: tr.move_bps,
            net_pnl_usd: tr.net_pnl_usd,
        })
        .collect();

    let setup = snap
        .last_ai
        .as_ref()
        .filter(|d| d.action == "LONG" || d.action == "SHORT")
        .map(|d| SetupDto {
            direction: d.action.clone(),
            confidence: d.confidence,
        })
        .or_else(|| {
            if snap.last_quant.action == "LONG" || snap.last_quant.action == "SHORT" {
                Some(SetupDto {
                    direction: snap.last_quant.action.clone(),
                    confidence: snap.last_quant.score.abs().clamp(0.0, 1.0),
                })
            } else {
                None
            }
        });

    ChartPayload {
        ticker,
        short_symbol,
        title,
        leverage,
        hist_candles,
        ticks,
        active_pos,
        pending,
        closed_trades,
        setup,
        is_ranging: snap.last_snap.is_ranging,
        range_high: snap.last_snap.range_high,
        range_low: snap.last_snap.range_low,
        range_pos_pct: snap.last_snap.range_pos_pct,
    }
}

pub fn bind_sync() -> Option<std::net::TcpListener> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let _ = listener.set_nonblocking(true);
    if let Ok(addr) = listener.local_addr() {
        ACTIVE_TV_PORT.store(addr.port(), Ordering::Relaxed);
    }
    Some(listener)
}

pub async fn serve(engine: Engine, std_listener: std::net::TcpListener) {
    let listener = match TcpListener::from_std(std_listener) {
        Ok(l) => l,
        Err(_) => return,
    };

    let http = reqwest::Client::new();
    let cache: CandleCache = Arc::new(Mutex::new(HashMap::new()));

    // Background pre-loader & continuous 5m HTF Trend sync:
    // 1) Warms 30-day chart histories for active ticker, watchlist & enabled instruments
    // 2) Continuously pushes 5m EMA-9/EMA-21 trend into engine for EVERY enabled/watchlist ticker
    //    so the Multi-Scanner strictly obeys trend direction even on background charts!
    {
        let eng_pre = engine.clone();
        let http_pre = http.clone();
        let cache_pre = cache.clone();
        tokio::spawn(async move {
            let mut first_pass = true;
            loop {
                let snap = eng_pre.snapshot();
                let mut tickers = Vec::new();
                tickers.push(snap.config.active_ticker.clone());
                for t in &snap.config.enabled_instruments {
                    if !tickers.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                        tickers.push(t.clone());
                    }
                }
                for t in &snap.config.watchlist {
                    if !tickers.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                        tickers.push(t.clone());
                    }
                }
                for t in &tickers {
                    let sym = short_sym(t);
                    let candles_5m = fetch_historical_candles(&http_pre, &cache_pre, &sym, "5m").await;
                    if candles_5m.len() >= 25 {
                        // Exact 5m EMA-9 vs EMA-21 trend in bps (scale-invariant!)
                        let mut ema9 = candles_5m[0].close;
                        let mut ema21 = candles_5m[0].close;
                        let a9 = 2.0 / 10.0;
                        let a21 = 2.0 / 22.0;
                        for c in &candles_5m[1..] {
                            if c.close > 0.0 {
                                ema9 = a9 * c.close + (1.0 - a9) * ema9;
                                ema21 = a21 * c.close + (1.0 - a21) * ema21;
                            }
                        }
                        let last_c = candles_5m.last().map(|c| c.close).unwrap_or(0.0);
                        if ema21 > 0.0 && last_c > 0.0 {
                            let price_vs_21 = ((last_c - ema21) / ema21) * 10_000.0;
                            let ema9_vs_21 = ((ema9 - ema21) / ema21) * 10_000.0;
                            let htf_trend_bps = 0.6 * price_vs_21 + 0.4 * ema9_vs_21;
                            eng_pre.update_htf_trend(t, htf_trend_bps);
                        }
                    }
                    if first_pass {
                        for interval in ["15m", "1h", "1m"] {
                            let _ = fetch_historical_candles(&http_pre, &cache_pre, &sym, interval).await;
                            tokio::time::sleep(Duration::from_millis(120)).await;
                        }
                    } else {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                }
                first_pass = false;
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
    }

    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            continue;
        };
        let eng = engine.clone();
        let http_c = http.clone();
        let cache_c = cache.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            let n = match socket.read(&mut buf).await {
                Ok(n) if n > 0 => n,
                _ => return,
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");

            let (content_type, body) = if path.starts_with("/api/chart") {
                let tf_secs = path
                    .split("tf=")
                    .nth(1)
                    .and_then(|s| s.split('&').next())
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(60);
                let payload = build_payload(&eng, &http_c, &cache_c, tf_secs).await;
                let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
                ("application/json; charset=utf-8", json)
            } else {
                ("text/html; charset=utf-8", TV_HTML.to_string())
            };

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                content_type,
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        });
    }
}

const TV_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>TradingView Chart</title>
<script src="https://unpkg.com/lightweight-charts@4.2.1/dist/lightweight-charts.standalone.production.js"></script>
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body { width: 100%; height: 100%; background: #131722; color: #d1d4dc; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; overflow: hidden; }
  #topbar {
    height: 32px; display: flex; align-items: center; gap: 6px; padding: 0 10px;
    background: #1a1e29; border-bottom: 1px solid #2a2e39; font-size: 12px; position: relative;
  }
  .tf-group { display: flex; gap: 3px; align-items: center; }
  .tf-btn, .ctrl-btn {
    background: #252a36; color: #9ca3af; border: none; border-radius: 3px;
    padding: 2px 7px; cursor: pointer; font-size: 11px; font-weight: 600;
  }
  .tf-btn.active, .ctrl-btn.active { background: #2962ff; color: #fff; }
  .ctrl-btn:hover, .tf-btn:hover { background: #363c4e; color: #fff; }
  #tf-dropdown {
    display: none; position: fixed; top: 34px; left: 10px; z-index: 1000;
    min-width: 145px; background: #1e222d; border: 1px solid #363c4e; border-radius: 6px;
    box-shadow: 0 8px 24px rgba(0,0,0,0.6); padding: 4px 0; font-size: 12px;
  }
  .tf-dd-sep {
    height: 1px; background: #2a2e39; margin: 4px 0;
  }
  .tf-dd-hdr {
    padding: 3px 10px 2px 10px; font-size: 9.5px; font-weight: 700;
    letter-spacing: 0.6px; color: #6b7280; text-transform: uppercase;
  }
  .tf-dd-row {
    display: flex; align-items: center; justify-content: space-between;
    padding: 5px 10px; cursor: pointer; color: #d1d4dc;
  }
  .tf-dd-row:hover { background: #2a2e39; }
  .tf-dd-row.active { color: #38bdf8; font-weight: 700; }
  .tf-star { color: #6b7280; font-size: 13px; padding: 0 4px; cursor: pointer; }
  .tf-star.starred { color: #f59e0b; }
  .pos-pill { margin-left: auto; padding: 2px 8px; border-radius: 4px; font-weight: 700; font-family: monospace; font-size: 11px; }
  .pos-win { background: rgba(38,166,154,0.2); color: #26a69a; border: 1px solid #26a69a; }
  .pos-loss { background: rgba(239,83,80,0.2); color: #ef5350; border: 1px solid #ef5350; }
  #chart-wrap { position: relative; width: 100%; height: calc(100% - 32px); }
  #chart { width: 100%; height: 100%; }
  #overlay { position: absolute; top: 0; left: 0; width: 100%; height: 100%; pointer-events: none; z-index: 10; }
  #ctx-menu {
    display: none; position: fixed; z-index: 999; min-width: 165px;
    background: #1e222d; border: 1px solid #363c4e; border-radius: 6px;
    box-shadow: 0 6px 20px rgba(0,0,0,0.55); padding: 4px 0; font-size: 12px;
  }
  .ctx-item {
    padding: 7px 12px; cursor: pointer; color: #d1d4dc; display: flex; align-items: center; gap: 8px;
  }
  .ctx-item:hover { background: #2962ff; color: #fff; }
</style>
</head>
<body>
<div id="topbar">
  <div class="tf-group" id="tf-fav-bar"></div>
  <button class="ctrl-btn" id="btn-tf-dd" title="All Timeframes (star to pin to toolbar)">▾</button>
  <button class="ctrl-btn" id="btn-reset" title="Reset zoom and center candles">↺ Reset View</button>
  <button class="ctrl-btn active" id="btn-autoscale" title="Toggle automatic Y-axis price scaling">Auto Scale: ON</button>
  <span id="setup-badge" style="font-size:11px;font-weight:700;color:#f59e0b;margin-left:4px;"></span>
  <div id="pos-pill" class="pos-pill" style="display:none;"></div>
</div>
<div id="tf-dropdown"></div>
<div id="chart-wrap">
  <div id="chart"></div>
  <canvas id="overlay"></canvas>
</div>
<div id="ctx-menu">
  <div class="ctx-item" id="ctx-reset">↺ Reset Chart View</div>
  <div class="ctx-item" id="ctx-autoscale">⇅ Toggle Auto Scale</div>
</div>

<script>
const TF_GROUPS = [
  { name: 'Seconds', items: [
    { secs: 5, label: '5s' },
    { secs: 15, label: '15s' },
    { secs: 30, label: '30s' },
  ]},
  { name: 'Minutes', items: [
    { secs: 60, label: '1m' },
    { secs: 180, label: '3m' },
    { secs: 300, label: '5m' },
    { secs: 900, label: '15m' },
    { secs: 1800, label: '30m' },
    { secs: 2700, label: '45m' },
  ]},
  { name: 'Hours', items: [
    { secs: 3600, label: '1h' },
    { secs: 7200, label: '2h' },
    { secs: 14400, label: '4h' },
  ]},
  { name: 'Days & Weeks', items: [
    { secs: 86400, label: '1D' },
    { secs: 604800, label: '1W' },
  ]},
];
const ALL_TFS = TF_GROUPS.flatMap(g => g.items);
let favTfs = [15, 60, 300, 900, 3600, 86400];
try {
  const savedFav = JSON.parse(localStorage.getItem('tv_fav_tfs') || 'null');
  if (Array.isArray(savedFav) && savedFav.length) favTfs = savedFav;
} catch (e) {}

let tfSecs = parseInt(localStorage.getItem('tv_last_tf') || '60', 10);
if (!ALL_TFS.some(t => t.secs === tfSecs)) tfSecs = 60;
let autoScale = true;
let lastTicker = "";
let lastSeriesLen = 0;
let lastPriceLineKey = "";
let priceLines = [];
let candleTicks = [];

const chartWrap = document.getElementById('chart-wrap');
const chartEl = document.getElementById('chart');
const overlayEl = document.getElementById('overlay');
const ctxMenu = document.getElementById('ctx-menu');
const tfDropdown = document.getElementById('tf-dropdown');
const tfFavBar = document.getElementById('tf-fav-bar');
const ctx2d = overlayEl.getContext('2d');

function selectTimeframe(secs) {
  saveViewportSettings();
  tfSecs = secs;
  try { localStorage.setItem('tv_last_tf', String(tfSecs)); } catch (e) {}
  lastTicker = "";
  lastSeriesLen = 0;
  renderTimeframeControls();
  refresh();
}

function toggleFavTf(secs) {
  if (favTfs.includes(secs)) {
    if (favTfs.length > 1) favTfs = favTfs.filter(s => s !== secs);
  } else {
    favTfs.push(secs);
    favTfs.sort((a, b) => a - b);
  }
  try { localStorage.setItem('tv_fav_tfs', JSON.stringify(favTfs)); } catch (e) {}
  renderTimeframeControls();
}

function renderTimeframeControls() {
  tfFavBar.innerHTML = '';
  const shown = favTfs.includes(tfSecs) ? favTfs : [...favTfs, tfSecs].sort((a, b) => a - b);
  for (const s of shown) {
    const info = ALL_TFS.find(t => t.secs === s);
    if (!info) continue;
    const btn = document.createElement('button');
    btn.className = 'tf-btn' + (s === tfSecs ? ' active' : '');
    btn.textContent = info.label;
    btn.onclick = () => selectTimeframe(s);
    tfFavBar.appendChild(btn);
  }

  tfDropdown.innerHTML = '';
  TF_GROUPS.forEach((grp, idx) => {
    if (idx > 0) {
      const sep = document.createElement('div');
      sep.className = 'tf-dd-sep';
      tfDropdown.appendChild(sep);
    }
    const hdr = document.createElement('div');
    hdr.className = 'tf-dd-hdr';
    hdr.textContent = grp.name;
    tfDropdown.appendChild(hdr);

    for (const t of grp.items) {
      const row = document.createElement('div');
      row.className = 'tf-dd-row' + (t.secs === tfSecs ? ' active' : '');
      const lbl = document.createElement('span');
      lbl.textContent = t.label;
      lbl.style.flex = '1';
      lbl.onclick = () => {
        tfDropdown.style.display = 'none';
        selectTimeframe(t.secs);
      };
      const star = document.createElement('span');
      const isFav = favTfs.includes(t.secs);
      star.className = 'tf-star' + (isFav ? ' starred' : '');
      star.textContent = isFav ? '★' : '☆';
      star.title = isFav ? 'Remove from toolbar' : 'Pin to toolbar';
      star.onclick = (e) => {
        e.stopPropagation();
        toggleFavTf(t.secs);
      };
      row.appendChild(lbl);
      row.appendChild(star);
      tfDropdown.appendChild(row);
    }
  });
}

document.getElementById('btn-tf-dd').addEventListener('click', (e) => {
  e.stopPropagation();
  const rect = e.target.getBoundingClientRect();
  tfDropdown.style.left = rect.left + 'px';
  tfDropdown.style.top = (rect.bottom + 2) + 'px';
  tfDropdown.style.display = tfDropdown.style.display === 'block' ? 'none' : 'block';
});
renderTimeframeControls();

const chart = LightweightCharts.createChart(chartEl, {
  layout: { background: { type: 'solid', color: '#131722' }, textColor: '#d1d4dc' },
  grid: { vertLines: { color: '#1e222d' }, horzLines: { color: '#1e222d' } },
  crosshair: { mode: LightweightCharts.CrosshairMode.Normal },
  rightPriceScale: { borderColor: '#2a2e39', autoScale: true },
  timeScale: { borderColor: '#2a2e39', timeVisible: true, secondsVisible: true },
});

const candleSeries = chart.addCandlestickSeries({
  upColor: '#26a69a', downColor: '#ef5350',
  borderUpColor: '#26a69a', borderDownColor: '#ef5350',
  wickUpColor: '#26a69a', wickDownColor: '#ef5350',
  priceFormat: { type: 'price', precision: 4, minMove: 0.0001 },
});

const ema9Series = chart.addLineSeries({ color: '#38bdf8', lineWidth: 1.5, priceLineVisible: false });
const ema21Series = chart.addLineSeries({ color: '#f59e0b', lineWidth: 1.5, priceLineVisible: false });

function updateAutoScaleBtn() {
  const asBtn = document.getElementById('btn-autoscale');
  asBtn.classList.toggle('active', autoScale);
  asBtn.textContent = autoScale ? 'Auto Scale: ON' : 'Auto Scale: OFF';
}

function saveViewportSettings() {
  try {
    const tsOpts = chart.timeScale().options();
    const range = chart.timeScale().getVisibleLogicalRange();
    localStorage.setItem('tv_vp_' + tfSecs, JSON.stringify({
      autoScale,
      barSpacing: tsOpts.barSpacing,
      from: range ? range.from : null,
      to: range ? range.to : null,
    }));
  } catch (e) {}
}

function restoreViewportSettings() {
  try {
    const raw = localStorage.getItem('tv_vp_' + tfSecs);
    if (!raw) {
      autoScale = true;
      updateAutoScaleBtn();
      chart.priceScale('right').applyOptions({ autoScale: true });
      const n = lastSeriesLen || 120;
      chart.timeScale().setVisibleLogicalRange({ from: Math.max(0, n - 120), to: n + 10 });
      return;
    }
    const vp = JSON.parse(raw);
    autoScale = vp.autoScale !== false;
    updateAutoScaleBtn();
    chart.priceScale('right').applyOptions({ autoScale });
    if (vp.barSpacing && Number.isFinite(vp.barSpacing)) {
      chart.timeScale().applyOptions({ barSpacing: vp.barSpacing });
    }
    const n = lastSeriesLen || 120;
    const span = (vp.from !== null && vp.to !== null && Number.isFinite(vp.from) && Number.isFinite(vp.to))
      ? Math.max(20, Math.min(400, vp.to - vp.from))
      : 120;
    chart.timeScale().setVisibleLogicalRange({ from: Math.max(0, n - span), to: n + 10 });
  } catch (e) {
    const n = lastSeriesLen || 120;
    chart.timeScale().setVisibleLogicalRange({ from: Math.max(0, n - 120), to: n + 10 });
  }
}

function resetChartView() {
  autoScale = true;
  updateAutoScaleBtn();
  chart.priceScale('right').applyOptions({ autoScale: true });
  const n = lastSeriesLen || 120;
  chart.timeScale().setVisibleLogicalRange({ from: Math.max(0, n - 120), to: n + 10 });
  try { localStorage.removeItem('tv_vp_' + tfSecs); } catch (e) {}
  setTimeout(drawOverlay, 30);
}

function drawOverlay() {
  const dpr = window.devicePixelRatio || 1;
  const w = chartEl.clientWidth;
  const h = chartEl.clientHeight;
  if (overlayEl.width !== Math.floor(w * dpr) || overlayEl.height !== Math.floor(h * dpr)) {
    overlayEl.width = Math.floor(w * dpr);
    overlayEl.height = Math.floor(h * dpr);
  }
  ctx2d.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx2d.clearRect(0, 0, w, h);

  if (!candleTicks.length) return;
  const ts = chart.timeScale();
  const halfLen = 13;

  for (const item of candleTicks) {
    const x = ts.timeToCoordinate(item.time);
    const y = candleSeries.priceToCoordinate(item.price);
    if (x === null || y === null || !Number.isFinite(x) || !Number.isFinite(y)) continue;
    ctx2d.save();
    ctx2d.strokeStyle = item.color;
    ctx2d.lineWidth = 2.5;
    ctx2d.lineCap = 'round';
    ctx2d.beginPath();
    ctx2d.moveTo(x - halfLen, y);
    ctx2d.lineTo(x + halfLen, y);
    ctx2d.stroke();
    ctx2d.restore();
  }
}

function resizeChart() {
  chart.applyOptions({ width: chartEl.clientWidth, height: chartEl.clientHeight });
  drawOverlay();
}
window.addEventListener('resize', resizeChart);

let saveTimer = null;
chart.timeScale().subscribeVisibleLogicalRangeChange(() => {
  drawOverlay();
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(saveViewportSettings, 350);
});
chart.timeScale().subscribeSizeChange(drawOverlay);

chartWrap.addEventListener('contextmenu', (e) => {
  e.preventDefault();
  tfDropdown.style.display = 'none';
  ctxMenu.style.display = 'block';
  const x = Math.min(e.clientX, window.innerWidth - 175);
  const y = Math.min(e.clientY, window.innerHeight - 75);
  ctxMenu.style.left = x + 'px';
  ctxMenu.style.top = y + 'px';
});
window.addEventListener('click', () => {
  ctxMenu.style.display = 'none';
  tfDropdown.style.display = 'none';
});
document.getElementById('ctx-reset').addEventListener('click', resetChartView);
document.getElementById('ctx-autoscale').addEventListener('click', () => {
  autoScale = !autoScale;
  updateAutoScaleBtn();
  chart.priceScale('right').applyOptions({ autoScale });
  saveViewportSettings();
  setTimeout(drawOverlay, 30);
});

document.getElementById('btn-reset').addEventListener('click', resetChartView);
document.getElementById('btn-autoscale').addEventListener('click', () => {
  autoScale = !autoScale;
  updateAutoScaleBtn();
  chart.priceScale('right').applyOptions({ autoScale });
  saveViewportSettings();
  setTimeout(drawOverlay, 30);
});

function buildCandles(hist, ticks, step) {
  const map = new Map();
  if (hist && hist.length && step >= 60) {
    for (const h of hist) {
      const b = Math.floor(h.time / step) * step;
      let c = map.get(b);
      if (!c) {
        c = { time: b, open: h.open, high: h.high, low: h.low, close: h.close };
        map.set(b, c);
      } else {
        if (h.high > c.high) c.high = h.high;
        if (h.low < c.low) c.low = h.low;
        c.close = h.close;
      }
    }
  }
  for (const tk of (ticks || [])) {
    const b = Math.floor(tk.t / step) * step;
    let c = map.get(b);
    if (!c) {
      c = { time: b, open: tk.p, high: tk.p, low: tk.p, close: tk.p };
      map.set(b, c);
    } else {
      if (tk.p > c.high) c.high = tk.p;
      if (tk.p < c.low) c.low = tk.p;
      c.close = tk.p;
    }
  }
  return Array.from(map.values()).sort((a, b) => a.time - b.time);
}

function calcEma(candles, period) {
  if (!candles.length) return [];
  const k = 2 / (period + 1);
  let ema = candles[0].close;
  return candles.map(c => {
    ema = c.close * k + ema * (1 - k);
    return { time: c.time, value: ema };
  });
}

function clearPriceLines() {
  for (const pl of priceLines) candleSeries.removePriceLine(pl);
  priceLines = [];
}

async function refresh() {
  try {
    const res = await fetch('/api/chart?tf=' + tfSecs);
    const data = await res.json();

    const candles = buildCandles(data.hist_candles, data.ticks, tfSecs);
    if (candles.length) {
      const ema9 = calcEma(candles, 9);
      const ema21 = calcEma(candles, 21);
      const switched = data.ticker !== lastTicker;
      if (switched || candles.length !== lastSeriesLen) {
        candleSeries.setData(candles);
        ema9Series.setData(ema9);
        ema21Series.setData(ema21);
        lastSeriesLen = candles.length;
        lastPriceLineKey = '';
        if (switched) {
          lastTicker = data.ticker;
          restoreViewportSettings();
        }
      } else {
        // Zero-flutter incremental update of only the active candle
        candleSeries.update(candles[candles.length - 1]);
        ema9Series.update(ema9[ema9.length - 1]);
        ema21Series.update(ema21[ema21.length - 1]);
      }
    }

    const posEl = document.getElementById('pos-pill');
    if (data.active_pos) {
      const p = data.active_pos;
      posEl.style.display = 'inline-block';
      posEl.className = 'pos-pill ' + (p.unrealized_pnl_usd >= 0 ? 'pos-win' : 'pos-loss');
      posEl.textContent = `${p.side} ${p.qty} | ${p.unrealized_bps >= 0 ? '+' : ''}${p.unrealized_bps.toFixed(1)}b ($${p.unrealized_pnl_usd >= 0 ? '+' : ''}${p.unrealized_pnl_usd.toFixed(4)})`;
    } else {
      posEl.style.display = 'none';
    }

    // Only rebuild price lines when their values actually change (prevents Y-axis flutter!)
    const plKey = JSON.stringify({
      t: data.ticker,
      p: data.active_pos ? [data.active_pos.entry_price, data.active_pos.tp_price, data.active_pos.sl_price, data.active_pos.side] : null,
      po: data.pending ? [data.pending.price, data.pending.side] : null,
      r: data.is_ranging ? [data.range_high, data.range_low] : null,
    });
    if (plKey !== lastPriceLineKey) {
      lastPriceLineKey = plKey;
      clearPriceLines();
      if (data.active_pos) {
        const p = data.active_pos;
        if (p.entry_price > 0) priceLines.push(candleSeries.createPriceLine({ price: p.entry_price, color: '#3b82f6', lineWidth: 2, lineStyle: 0, axisLabelVisible: true, title: `ENTRY ${p.side}` }));
        if (p.tp_price > 0) priceLines.push(candleSeries.createPriceLine({ price: p.tp_price, color: '#22c55e', lineWidth: 2, lineStyle: 2, axisLabelVisible: true, title: 'TP' }));
        if (p.sl_price > 0) priceLines.push(candleSeries.createPriceLine({ price: p.sl_price, color: p.be_armed ? '#f59e0b' : '#ef4444', lineWidth: 2, lineStyle: 2, axisLabelVisible: true, title: p.be_armed ? 'BE STOP' : 'SL' }));
      }
      if (data.pending && data.pending.price > 0) {
        priceLines.push(candleSeries.createPriceLine({ price: data.pending.price, color: '#38bdf8', lineWidth: 2, lineStyle: 3, axisLabelVisible: true, title: `LIMIT ${data.pending.side}` }));
      }
      if (data.is_ranging && data.range_high > 0 && data.range_low > 0) {
        const rngTf = (data.hist_candles && data.hist_candles.length >= 15) ? '45m' : '3m';
        priceLines.push(candleSeries.createPriceLine({ price: data.range_high, color: '#a855f7', lineWidth: 1, lineStyle: 2, axisLabelVisible: true, title: `${rngTf} RANGE TOP` }));
        priceLines.push(candleSeries.createPriceLine({ price: data.range_low, color: '#a855f7', lineWidth: 1, lineStyle: 2, axisLabelVisible: true, title: `${rngTf} RANGE BOT` }));
      }
    }

    const markers = [];
    const nextTicks = [];
    const minT = candles.length ? candles[0].time : 0;
    const maxT = candles.length ? candles[candles.length - 1].time : 0;

    if (data.active_pos && candles.length) {
      const p = data.active_pos;
      const t = Math.max(minT, Math.floor(p.opened_at / tfSecs) * tfSecs);
      const isLong = p.side === 'LONG';
      nextTicks.push({ time: t, price: p.entry_price, color: '#3b82f6' });
      markers.push({
        time: t, position: isLong ? 'belowBar' : 'aboveBar',
        color: isLong ? '#26a69a' : '#ef5350',
        shape: isLong ? 'arrowUp' : 'arrowDown',
        text: `${p.side} ${p.qty}`,
      });
    }

    for (const tr of (data.closed_trades || [])) {
      const et = Math.floor(tr.opened_at / tfSecs) * tfSecs;
      const ct = Math.floor(tr.closed_at / tfSecs) * tfSecs;
      if (ct < minT) continue;
      const isLong = tr.side === 'LONG';
      const isWin = tr.net_pnl_usd > 0;
      if (et >= minT) {
        nextTicks.push({ time: et, price: tr.entry_price, color: '#3b82f6' });
        markers.push({
          time: et, position: isLong ? 'belowBar' : 'aboveBar',
          color: isLong ? '#26a69a' : '#ef5350',
          shape: isLong ? 'arrowUp' : 'arrowDown',
          text: isLong ? 'LONG' : 'SHORT',
        });
      }
      const exitT = Math.max(minT, ct);
      nextTicks.push({ time: exitT, price: tr.exit_price, color: isWin ? '#22c55e' : '#ef4444' });
      markers.push({
        time: exitT, position: isLong ? 'aboveBar' : 'belowBar',
        color: isWin ? '#26a69a' : '#ef5350',
        shape: 'circle',
        text: `${isWin ? 'WIN' : 'LOSS'} ${tr.move_bps >= 0 ? '+' : ''}${tr.move_bps.toFixed(1)}b`,
      });
    }

    const setupEl = document.getElementById('setup-badge');
    if (data.setup && candles.length) {
      const isLong = data.setup.direction === 'LONG';
      setupEl.textContent = `⚡ ${data.setup.direction} SETUP (${Math.round(data.setup.confidence * 100)}%)`;
      markers.push({
        time: maxT, position: isLong ? 'belowBar' : 'aboveBar',
        color: '#f59e0b',
        shape: isLong ? 'arrowUp' : 'arrowDown',
        text: `⚡ ${data.setup.direction}`,
      });
    } else {
      setupEl.textContent = '';
    }

    markers.sort((a, b) => a.time - b.time);
    candleSeries.setMarkers(markers);
    candleTicks = nextTicks;
    drawOverlay();
  } catch (e) {}
}

refresh();
setInterval(refresh, 500);
</script>
</body>
</html>
"##;
