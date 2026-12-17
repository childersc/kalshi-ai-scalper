use crate::config::Config;
use crate::kalshi::{self, Orderbook, PerpMarket, PerpTrade};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceTick {
    pub ts_sec: f64,
    pub bid: f64,
    pub ask: f64,
    pub mid: f64,
    pub ref_price: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MicrostructureSnapshot {
    pub ticker: String,
    pub timestamp: DateTime<Utc>,
    pub best_bid: f64,
    pub best_ask: f64,
    pub mid_price: f64,
    pub reference_price: f64,
    pub basis_bps: f64,
    pub ref_momentum_bps: f64,
    pub spread_bps: f64,
    pub obi: f64,
    pub tape_delta: f64,
    pub ema_fast: f64,
    pub ema_slow: f64,
    pub ema_diff_bps: f64,
    pub ema_macro: f64,
    pub macro_trend_bps: f64,
    pub macro_trend: String, // BULL, BEAR, FLAT
    pub rsi14: f64,
    pub z_score: f64,
    pub volatility_bps: f64,
    pub maker_rt_fee_bps: f64,
    pub taker_rt_fee_bps: f64,
    pub tick_count: usize,
    pub consec_bull_ticks: usize,
    pub consec_bear_ticks: usize,
    pub range_high: f64,
    pub range_low: f64,
    pub range_width_bps: f64,
    pub range_pos_pct: f64,
    pub is_ranging: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuantSignal {
    pub action: String, // LONG, SHORT, HOLD
    pub score: f64,
    pub entry_style: String, // TAKER, MAKER
    pub target_price: f64,
    pub setup_triggered: bool,
    pub reason: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ActivePositionView {
    pub ticker: String,
    pub side: String,
    pub qty: f64,
    pub entry_price: f64,
    pub best_favorable_bps: f64,
    pub hold_seconds: f64,
}

#[derive(Debug, Clone)]
pub struct ExitDecision {
    pub should_exit: bool,
    pub exit_price: f64,
    pub use_taker: bool,
    pub unrealized_bps: f64,
    pub reason: String,
}

pub struct MicrostructureTracker {
    ticker: String,
    max_ticks: usize,
    ticks: VecDeque<PriceTick>,
    ema_fast: f64,
    ema_slow: f64,
    ema_macro: f64,
    ref_ema_fast: f64,
    ref_ema_slow: f64,
    tick_count: usize,
    consec_bull: usize,
    consec_bear: usize,
    htf_range_high: f64,
    htf_range_low: f64,
    htf_trend_bps: Option<f64>,
}

impl MicrostructureTracker {
    pub fn new(max_ticks: usize) -> Self {
        Self {
            ticker: String::new(),
            max_ticks: max_ticks.max(60),
            ticks: VecDeque::with_capacity(max_ticks.max(60)),
            ema_fast: 0.0,
            ema_slow: 0.0,
            ema_macro: 0.0,
            ref_ema_fast: 0.0,
            ref_ema_slow: 0.0,
            tick_count: 0,
            consec_bull: 0,
            consec_bear: 0,
            htf_range_high: 0.0,
            htf_range_low: 0.0,
            htf_trend_bps: None,
        }
    }

    pub fn set_htf_range(&mut self, ticker: &str, high: f64, low: f64) {
        if self.ticker.eq_ignore_ascii_case(ticker) && high > low && low > 0.0 {
            self.htf_range_high = high;
            self.htf_range_low = low;
        }
    }

    pub fn set_htf_trend(&mut self, ticker: &str, trend_bps: f64) {
        if self.ticker.eq_ignore_ascii_case(ticker) && trend_bps.is_finite() {
            self.htf_trend_bps = Some(trend_bps);
        }
    }

    pub fn reset(&mut self, ticker: &str) {
        self.ticker = ticker.to_string();
        self.ticks.clear();
        self.ema_fast = 0.0;
        self.ema_slow = 0.0;
        self.ema_macro = 0.0;
        self.ref_ema_fast = 0.0;
        self.ref_ema_slow = 0.0;
        self.tick_count = 0;
        self.consec_bull = 0;
        self.consec_bear = 0;
        self.htf_range_high = 0.0;
        self.htf_range_low = 0.0;
        self.htf_trend_bps = None;
    }

    pub fn history(&self) -> Vec<PriceTick> {
        self.ticks.iter().cloned().collect()
    }

    pub fn update(
        &mut self,
        mkt: &PerpMarket,
        ob: &Orderbook,
        trades: &[PerpTrade],
        maker_fee_bps: f64,
        taker_fee_bps: f64,
    ) -> MicrostructureSnapshot {
        if self.ticker != mkt.ticker {
            self.reset(&mkt.ticker);
        }

        let now = Utc::now();
        let mid = if ob.mid_price > 0.0 {
            ob.mid_price
        } else if ob.best_bid > 0.0 && ob.best_ask > 0.0 {
            (ob.best_bid + ob.best_ask) * 0.5
        } else {
            kalshi::parse_f64(&mkt.price)
        };
        let ref_px = mkt.ref_price_f64();

        if mid > 0.0 {
            self.tick_count += 1;
            if self.tick_count == 1 {
                self.ema_fast = mid;
                self.ema_slow = mid;
                self.ema_macro = mid;
            } else {
                let af = 2.0 / 7.0; // EMA-6
                let aslow = 2.0 / 21.0; // EMA-20
                let amacro = 2.0 / 181.0; // EMA-180 (~1 min macro trend)
                self.ema_fast = af * mid + (1.0 - af) * self.ema_fast;
                self.ema_slow = aslow * mid + (1.0 - aslow) * self.ema_slow;
                self.ema_macro = amacro * mid + (1.0 - amacro) * self.ema_macro;
            }
            if ref_px > 0.0 {
                if self.ref_ema_fast == 0.0 {
                    self.ref_ema_fast = ref_px;
                    self.ref_ema_slow = ref_px;
                } else {
                    let raf = 2.0 / 5.0; // Oracle EMA-4 (fast lead signal)
                    let ras = 2.0 / 13.0; // Oracle EMA-12
                    self.ref_ema_fast = raf * ref_px + (1.0 - raf) * self.ref_ema_fast;
                    self.ref_ema_slow = ras * ref_px + (1.0 - ras) * self.ref_ema_slow;
                }
            }
            if self.ticks.len() >= self.max_ticks {
                self.ticks.pop_front();
            }
            self.ticks.push_back(PriceTick {
                ts_sec: now.timestamp_millis() as f64 / 1000.0,
                bid: ob.best_bid,
                ask: ob.best_ask,
                mid,
                ref_price: ref_px,
            });
        }

        // Top-of-book weighted Orderbook Imbalance (L1=55%, L2=30%, L3=15% — ignores deep spoof walls!)
        let weights = [0.55f64, 0.30, 0.15];
        let mut bid_w = 0.0;
        let mut ask_w = 0.0;
        for (i, w) in weights.iter().enumerate() {
            if let Some(l) = ob.bids.get(i) {
                bid_w += l.qty * w;
            }
            if let Some(l) = ob.asks.get(i) {
                ask_w += l.qty * w;
            }
        }
        let obi = if bid_w + ask_w > 0.0 {
            (bid_w - ask_w) / (bid_w + ask_w)
        } else {
            0.0
        };

        // Recent Tape Delta (last 20 trades)
        let mut buy_v = 0.0;
        let mut sell_v = 0.0;
        for tr in trades.iter().take(20) {
            let c = kalshi::parse_f64(&tr.count);
            if tr.taker_side.eq_ignore_ascii_case("bid") {
                buy_v += c;
            } else {
                sell_v += c;
            }
        }
        let tape_delta = if buy_v + sell_v > 0.0 {
            (buy_v - sell_v) / (buy_v + sell_v)
        } else {
            0.0
        };

        let basis_bps = if ref_px > 0.0 && mid > 0.0 {
            ((mid - ref_px) / ref_px) * 10_000.0
        } else {
            0.0
        };

        let ref_momentum_bps = if self.ref_ema_slow > 0.0 {
            ((self.ref_ema_fast - self.ref_ema_slow) / self.ref_ema_slow) * 10_000.0
        } else {
            0.0
        };

        let ema_diff_bps = if self.ema_slow > 0.0 {
            ((self.ema_fast - self.ema_slow) / self.ema_slow) * 10_000.0
        } else {
            0.0
        };

        let (rsi14, z_score, vol_bps) = compute_window_stats(&self.ticks);

        // Compute directional composite for multi-tick persistence tracking
        let raw_dir = composite_score(obi, tape_delta, ema_diff_bps, basis_bps, ref_momentum_bps);
        if raw_dir >= 0.14 {
            self.consec_bull += 1;
            self.consec_bear = 0;
        } else if raw_dir <= -0.14 {
            self.consec_bear += 1;
            self.consec_bull = 0;
        } else {
            self.consec_bull = 0;
            self.consec_bear = 0;
        }

        let tick_macro_bps = if self.ema_macro > 0.0 && mid > 0.0 {
            ((mid - self.ema_macro) / self.ema_macro) * 10_000.0
        } else {
            0.0
        };
        let (macro_trend_bps, trend_thresh) = match self.htf_trend_bps {
            Some(htf_bps) => (htf_bps, 6.0),
            None => (tick_macro_bps, 3.0),
        };
        let macro_trend = if macro_trend_bps >= trend_thresh {
            "BULL"
        } else if macro_trend_bps <= -trend_thresh {
            "BEAR"
        } else {
            "FLAT"
        }
        .to_string();

        // Prefer Higher-Timeframe (30-60m) range when available; fall back to 360-tick rolling range
        let (range_high, range_low) = if self.htf_range_high > self.htf_range_low && self.htf_range_low > 0.0 {
            (self.htf_range_high, self.htf_range_low)
        } else {
            let r_start = self.ticks.len().saturating_sub(360);
            let mut rh = 0.0_f64;
            let mut rl = f64::INFINITY;
            for tk in self.ticks.iter().skip(r_start) {
                if tk.mid > 0.0 {
                    if tk.mid > rh {
                        rh = tk.mid;
                    }
                    if tk.mid < rl {
                        rl = tk.mid;
                    }
                }
            }
            if !rl.is_finite() || rh <= 0.0 {
                (mid, mid)
            } else {
                (rh, rl)
            }
        };
        let range_span = (range_high - range_low).max(0.0);
        let range_width_bps = if mid > 0.0 {
            (range_span / mid) * 10_000.0
        } else {
            0.0
        };
        let raw_pos_pct = if range_span > 1e-12 {
            (mid - range_low) / range_span * 100.0
        } else {
            50.0
        };
        let range_broken = raw_pos_pct < -5.0 || raw_pos_pct > 105.0;
        let range_pos_pct = raw_pos_pct.clamp(0.0, 100.0);
        let is_ranging = self.tick_count >= 20
            && !range_broken
            && macro_trend_bps.abs() < 5.0
            && range_width_bps >= 3.0;

        MicrostructureSnapshot {
            ticker: mkt.ticker.clone(),
            timestamp: now,
            best_bid: ob.best_bid,
            best_ask: ob.best_ask,
            mid_price: mid,
            reference_price: ref_px,
            basis_bps,
            ref_momentum_bps,
            spread_bps: ob.spread_bps,
            obi,
            tape_delta,
            ema_fast: self.ema_fast,
            ema_slow: self.ema_slow,
            ema_diff_bps,
            ema_macro: self.ema_macro,
            macro_trend_bps,
            macro_trend,
            rsi14,
            z_score,
            volatility_bps: vol_bps,
            maker_rt_fee_bps: maker_fee_bps * 2.0,
            taker_rt_fee_bps: taker_fee_bps * 2.0,
            tick_count: self.tick_count,
            consec_bull_ticks: self.consec_bull,
            consec_bear_ticks: self.consec_bear,
            range_high,
            range_low,
            range_width_bps,
            range_pos_pct,
            is_ranging,
        }
    }
}

/// Hard directional bias & macro trend gate enforced across Quant, Hybrid, AND AI Autonomous modes.
pub fn is_direction_allowed(
    bias: crate::config::DirectionBias,
    snap: &MicrostructureSnapshot,
    side: &str,
) -> Result<(), String> {
    use crate::config::DirectionBias;
    match bias {
        DirectionBias::LongOnly => {
            if side == "SHORT" {
                Err("Direction Bias locked to LONG ONLY".into())
            } else {
                Ok(())
            }
        }
        DirectionBias::ShortOnly => {
            if side == "LONG" {
                Err("Direction Bias locked to SHORT ONLY".into())
            } else {
                Ok(())
            }
        }
        DirectionBias::AutoTrend | DirectionBias::Both => {
            if snap.macro_trend == "BEAR" && side == "LONG" {
                Err(format!(
                    "Trend Guard blocked counter-trend LONG (Macro BEAR {:+.1}bps)",
                    snap.macro_trend_bps
                ))
            } else if snap.macro_trend == "BULL" && side == "SHORT" {
                Err(format!(
                    "Trend Guard blocked counter-trend SHORT (Macro BULL {:+.1}bps)",
                    snap.macro_trend_bps
                ))
            } else {
                Ok(())
            }
        }
    }
}

fn composite_score(
    obi: f64,
    tape_delta: f64,
    ema_diff_bps: f64,
    _basis_bps: f64,
    ref_momentum_bps: f64,
) -> f64 {
    let ema_norm = (ema_diff_bps / 4.0).clamp(-1.0, 1.0);
    let ref_mom_norm = (ref_momentum_bps / 3.0).clamp(-1.0, 1.0);

    // Pure directional confluence (immune to persistent Perps funding basis discounts like -6bps on KXBTCPERP!)
    0.30 * obi + 0.28 * tape_delta + 0.24 * ema_norm + 0.18 * ref_mom_norm
}

fn compute_window_stats(ticks: &VecDeque<PriceTick>) -> (f64, f64, f64) {
    let n = ticks.len();
    if n < 3 {
        return (50.0, 0.0, 0.0);
    }

    // RSI over ~40 ticks (~12-15 seconds at 300ms polling, instead of hyper-noisy 4-second RSI)
    let start = n.saturating_sub(40);
    let mut gains = 0.0;
    let mut losses = 0.0;
    for i in (start + 1)..n {
        let diff = ticks[i].mid - ticks[i - 1].mid;
        if diff > 0.0 {
            gains += diff;
        } else {
            losses += -diff;
        }
    }
    let rsi = if gains + losses < 1e-12 {
        50.0
    } else if losses < 1e-12 {
        100.0
    } else {
        100.0 - (100.0 / (1.0 + gains / losses))
    };

    // Bollinger Z-score & realized volatility bps over last 50 ticks (~15-20 seconds)
    let w_start = n.saturating_sub(50);
    let slice_len = (n - w_start) as f64;
    let mean: f64 = ticks.iter().skip(w_start).map(|t| t.mid).sum::<f64>() / slice_len;
    let var: f64 = ticks
        .iter()
        .skip(w_start)
        .map(|t| (t.mid - mean).powi(2))
        .sum::<f64>()
        / slice_len;
    let std_dev = var.sqrt();
    let latest = ticks.back().map(|t| t.mid).unwrap_or(mean);
    let z = if std_dev > 1e-9 {
        (latest - mean) / std_dev
    } else {
        0.0
    };
    let vol_bps = if mean > 0.0 {
        (std_dev / mean) * 10_000.0
    } else {
        0.0
    };

    (rsi, z, vol_bps)
}

pub fn effective_leverage(cfg: &Config, mkt: Option<&PerpMarket>) -> f64 {
    let mut lev = cfg.max_leverage.clamp(1.0, 20.0);
    if let Some(m) = mkt {
        if m.leverage_estimate >= 1.0 && m.leverage_estimate < lev {
            lev = m.leverage_estimate;
        }
    }
    (lev * 100.0).round() / 100.0
}

pub fn calculate_position_size(
    cfg: &Config,
    mkt: &PerpMarket,
    price: f64,
    available_cash_usd: f64,
    current_locked_margin_usd: f64,
) -> (f64, f64, f64) {
    if price <= 0.0 || available_cash_usd <= 0.25 {
        return (0.0, 0.0, 1.0);
    }
    let lev = effective_leverage(cfg, Some(mkt));
    // Always size dynamically from LIVE equity divided evenly across all enabled instruments (1%..=100%, with 2% fee cushion)
    let slots = cfg.enabled_instruments.len().max(1) as f64;
    let total_live_equity = available_cash_usd + current_locked_margin_usd.max(0.0);
    let pct = cfg.equity_pct_per_trade.clamp(1.0, 100.0) / 100.0;
    let per_instrument_budget = (total_live_equity / slots) * pct * 0.98;
    let margin_budget = per_instrument_budget.min(available_cash_usd * 0.98);
    if margin_budget <= 0.20 {
        return (0.0, 0.0, lev);
    }
    let max_notional = margin_budget * lev;
    let raw_qty = max_notional / price;
    let qty = kalshi::snap_quantity(raw_qty, &mkt.minimum_quantity, mkt.fractional_trading_enabled);
    if qty <= 0.0 {
        return (0.0, 0.0, lev);
    }
    let margin_used = (qty * price) / lev;
    (qty, margin_used, lev)
}

/// Returns true when the macro trend is flat/sideways (< 4.0 bps EMA-180 slope),
/// indicating a choppy range-bound market where Mean-Reversion (Fade) outperforms Momentum.
pub fn is_choppy_regime(snap: &MicrostructureSnapshot) -> bool {
    snap.macro_trend_bps.abs() < 4.0
}

/// Automatically flips momentum signals to Mean-Reversion (Fade) in choppy/flat markets,
/// while preserving trend-following Momentum when a real macro trend (>= 4.0 bps) is active.
pub fn apply_auto_regime(snap: &MicrostructureSnapshot, raw_side: &str) -> (&'static str, bool) {
    let is_long = raw_side.eq_ignore_ascii_case("LONG");
    if is_choppy_regime(snap) {
        if is_long {
            ("SHORT", true)
        } else {
            ("LONG", true)
        }
    } else if is_long {
        ("LONG", false)
    } else {
        ("SHORT", false)
    }
}

pub fn evaluate_entry(
    cfg: &Config,
    mkt: &PerpMarket,
    snap: &MicrostructureSnapshot,
    maker_fee_bps: f64,
    taker_fee_bps: f64,
) -> QuantSignal {
    if !mkt.is_tradable() {
        return QuantSignal {
            action: "HOLD".into(),
            reason: format!("Market status is {}", mkt.status),
            ..Default::default()
        };
    }
    if snap.best_bid <= 0.0 || snap.best_ask <= 0.0 {
        return QuantSignal {
            action: "HOLD".into(),
            reason: "Waiting for two-sided Perps orderbook".into(),
            ..Default::default()
        };
    }
    if snap.tick_count < 8 {
        return QuantSignal {
            action: "HOLD".into(),
            reason: format!("Warming up indicators ({}/8 ticks)...", snap.tick_count),
            ..Default::default()
        };
    }
    if snap.spread_bps > cfg.max_spread_bps {
        return QuantSignal {
            action: "HOLD".into(),
            reason: format!(
                "Spread {:.1} bps > max {:.1} bps",
                snap.spread_bps, cfg.max_spread_bps
            ),
            ..Default::default()
        };
    }

    let style = if cfg.prefer_maker_orders {
        "MAKER"
    } else {
        "TAKER"
    };
    // v3.2.0 always places a resting Maker Take-Profit (2 bps):
    // Maker entry + Maker TP = 4 bps RT; Taker entry + Maker TP = 14 bps RT
    let expected_rt_fee_bps = if cfg.prefer_maker_orders {
        maker_fee_bps * 2.0
    } else {
        taker_fee_bps + maker_fee_bps
    };
    let expected_net_edge = cfg.take_profit_bps - expected_rt_fee_bps;
    if expected_net_edge <= 0.0 || (cfg.min_net_edge_bps > 0.0 && expected_net_edge < cfg.min_net_edge_bps) {
        return QuantSignal {
            action: "HOLD".into(),
            entry_style: style.into(),
            reason: format!(
                "Fee gate: TP {:.0}bps - est fee {:.0}bps = {:+.1}bps (raise TP or enable Maker)",
                cfg.take_profit_bps, expected_rt_fee_bps, expected_net_edge
            ),
            ..Default::default()
        };
    }

    let score = composite_score(
        snap.obi,
        snap.tape_delta,
        snap.ema_diff_bps,
        snap.basis_bps,
        snap.ref_momentum_bps,
    );

    if snap.volatility_bps < 0.8 && snap.basis_bps.abs() < 3.0 {
        return QuantSignal {
            action: "HOLD".into(),
            score,
            entry_style: style.into(),
            reason: format!(
                "Dead chop filter: vol {:.1}bps too quiet (basis {:+.1}bps)",
                snap.volatility_bps, snap.basis_bps
            ),
            ..Default::default()
        };
    }

    // --- RANGE DETECTION: ONLY TRADE TOP (>=78%) OR BOTTOM (<=22%) OF THE RANGE ---
    if snap.is_ranging {
        if snap.range_pos_pct > 22.0 && snap.range_pos_pct < 78.0 {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason: format!(
                    "RANGING ({:.1}bps wide): blocking mid-range entry at {:.0}% — waiting for Bottom (<22%) or Top (>78%)",
                    snap.range_width_bps, snap.range_pos_pct
                ),
                ..Default::default()
            };
        }
        if snap.range_pos_pct <= 22.0 {
            let support_ok = snap.rsi14 <= 48.0 || snap.z_score <= -0.5 || snap.obi > -0.15;
            if !support_ok {
                return QuantSignal {
                    action: "HOLD".into(),
                    score,
                    entry_style: style.into(),
                    reason: format!(
                        "At Range Bottom ({:.0}%), waiting for support bounce (RSI {:.0}, OBI {:+.2})",
                        snap.range_pos_pct, snap.rsi14, snap.obi
                    ),
                    ..Default::default()
                };
            }
            if let Err(reason) = is_direction_allowed(cfg.direction_bias, snap, "LONG") {
                return QuantSignal {
                    action: "HOLD".into(),
                    score,
                    entry_style: style.into(),
                    reason,
                    ..Default::default()
                };
            }
            let px = if style == "MAKER" { snap.best_bid } else { snap.best_ask };
            return QuantSignal {
                action: "LONG".into(),
                score: score.abs().max(0.55),
                entry_style: style.into(),
                target_price: px,
                setup_triggered: true,
                reason: format!(
                    "LONG [RANGE BOTTOM {:.0}%] (Width {:.1}bps | Low ${:.4} | RSI {:.0})",
                    snap.range_pos_pct, snap.range_width_bps, snap.range_low, snap.rsi14
                ),
            };
        }
        if snap.range_pos_pct >= 78.0 {
            let resist_ok = snap.rsi14 >= 52.0 || snap.z_score >= 0.5 || snap.obi < 0.15;
            if !resist_ok {
                return QuantSignal {
                    action: "HOLD".into(),
                    score,
                    entry_style: style.into(),
                    reason: format!(
                        "At Range Top ({:.0}%), waiting for resistance rejection (RSI {:.0}, OBI {:+.2})",
                        snap.range_pos_pct, snap.rsi14, snap.obi
                    ),
                    ..Default::default()
                };
            }
            if let Err(reason) = is_direction_allowed(cfg.direction_bias, snap, "SHORT") {
                return QuantSignal {
                    action: "HOLD".into(),
                    score,
                    entry_style: style.into(),
                    reason,
                    ..Default::default()
                };
            }
            let px = if style == "MAKER" { snap.best_ask } else { snap.best_bid };
            return QuantSignal {
                action: "SHORT".into(),
                score: -score.abs().max(0.55),
                entry_style: style.into(),
                target_price: px,
                setup_triggered: true,
                reason: format!(
                    "SHORT [RANGE TOP {:.0}%] (Width {:.1}bps | High ${:.4} | RSI {:.0})",
                    snap.range_pos_pct, snap.range_width_bps, snap.range_high, snap.rsi14
                ),
            };
        }
    }

    // Strict Regime Separation:
    // - If market is SIDEWAYS (macro_trend == "FLAT"), ONLY take range-bound trades (handled above).
    // - Never take random momentum/fade entries in a sideways market!
    if snap.macro_trend == "FLAT" {
        return QuantSignal {
            action: "HOLD".into(),
            score,
            entry_style: style.into(),
            reason: format!(
                "SIDEWAYS market ({:+.1}bps): waiting for valid Range Bottom (<=22%) or Top (>=78%)",
                snap.macro_trend_bps
            ),
            ..Default::default()
        };
    }

    let thresh = cfg.signal_threshold.clamp(0.05, 0.80);

    let bull_factors = (snap.ref_momentum_bps > 0.4 || snap.basis_bps < -2.0) as u8
        + (snap.ema_diff_bps > 0.3) as u8
        + (snap.obi > 0.12) as u8
        + (snap.tape_delta > 0.10) as u8;
    let bear_factors = (snap.ref_momentum_bps < -0.4 || snap.basis_bps > 2.0) as u8
        + (snap.ema_diff_bps < -0.3) as u8
        + (snap.obi < -0.12) as u8
        + (snap.tape_delta < -0.10) as u8;

    if score >= thresh {
        // Block only true blow-off exhaustion tops (not normal breakout momentum!)
        if snap.rsi14 > 84.0 || snap.z_score > 2.8 || snap.basis_bps > 25.0 {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason: format!(
                    "Blocked blow-off top LONG (RSI {:.0}, Z {:+.1}, Basis {:+.1}bps)",
                    snap.rsi14, snap.z_score, snap.basis_bps
                ),
                ..Default::default()
            };
        }
        if bull_factors < 2 || snap.consec_bull_ticks < 2 {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason: format!(
                    "Confirming LONG ({}/2 ticks, {}/4 factors | score {:+.2})",
                    snap.consec_bull_ticks, bull_factors, score
                ),
                ..Default::default()
            };
        }
        let (final_side, faded) = apply_auto_regime(snap, "LONG");
        if let Err(reason) = is_direction_allowed(cfg.direction_bias, snap, final_side) {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason,
                ..Default::default()
            };
        }
        let px = if final_side == "LONG" {
            if style == "MAKER" { snap.best_bid } else { snap.best_ask }
        } else {
            if style == "MAKER" { snap.best_ask } else { snap.best_bid }
        };
        let tag = if faded { "AUTO-FADE CHOP" } else { "TREND MOMENTUM" };
        return QuantSignal {
            action: final_side.into(),
            score,
            entry_style: style.into(),
            target_price: px,
            setup_triggered: true,
            reason: format!(
                "{} [{}] ({}/4 factors | Macro {} {:+.1}bps, OBI {:+.2})",
                final_side, tag, bull_factors, snap.macro_trend, snap.macro_trend_bps, snap.obi
            ),
        };
    }

    if score <= -thresh {
        if snap.rsi14 < 16.0 || snap.z_score < -2.8 || snap.basis_bps < -25.0 {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason: format!(
                    "Blocked capitulation bottom SHORT (RSI {:.0}, Z {:+.1}, Basis {:+.1}bps)",
                    snap.rsi14, snap.z_score, snap.basis_bps
                ),
                ..Default::default()
            };
        }
        if bear_factors < 2 || snap.consec_bear_ticks < 2 {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason: format!(
                    "Confirming SHORT ({}/2 ticks, {}/4 factors | score {:+.2})",
                    snap.consec_bear_ticks, bear_factors, score
                ),
                ..Default::default()
            };
        }
        let (final_side, faded) = apply_auto_regime(snap, "SHORT");
        if let Err(reason) = is_direction_allowed(cfg.direction_bias, snap, final_side) {
            return QuantSignal {
                action: "HOLD".into(),
                score,
                entry_style: style.into(),
                reason,
                ..Default::default()
            };
        }
        let px = if final_side == "LONG" {
            if style == "MAKER" { snap.best_bid } else { snap.best_ask }
        } else {
            if style == "MAKER" { snap.best_ask } else { snap.best_bid }
        };
        let tag = if faded { "AUTO-FADE CHOP" } else { "TREND MOMENTUM" };
        return QuantSignal {
            action: final_side.into(),
            score,
            entry_style: style.into(),
            target_price: px,
            setup_triggered: true,
            reason: format!(
                "{} [{}] ({}/4 factors | Macro {} {:+.1}bps, OBI {:+.2})",
                final_side, tag, bear_factors, snap.macro_trend, snap.macro_trend_bps, snap.obi
            ),
        };
    }

    QuantSignal {
        action: "HOLD".into(),
        score,
        entry_style: style.into(),
        reason: format!(
            "Scanning (score {:+.2} / ±{:.2} | RefMom {:+.1}bps, Basis {:+.1}bps, Vol {:.1}bps)",
            score, thresh, snap.ref_momentum_bps, snap.basis_bps, snap.volatility_bps
        ),
        ..Default::default()
    }
}

pub fn evaluate_position_exit(
    cfg: &Config,
    snap: &MicrostructureSnapshot,
    pos: &ActivePositionView,
) -> ExitDecision {
    let exit_px = if pos.side == "LONG" {
        if snap.best_bid > 0.0 {
            snap.best_bid
        } else {
            snap.mid_price
        }
    } else if snap.best_ask > 0.0 {
        snap.best_ask
    } else {
        snap.mid_price
    };

    if exit_px <= 0.0 || pos.entry_price <= 0.0 {
        return ExitDecision {
            should_exit: false,
            exit_price: 0.0,
            use_taker: true,
            unrealized_bps: 0.0,
            reason: "Waiting for mark price".into(),
        };
    }

    let raw_ratio = if pos.side == "LONG" {
        (exit_px - pos.entry_price) / pos.entry_price
    } else {
        (pos.entry_price - exit_px) / pos.entry_price
    };
    // IEEE-754 safe rounding to 0.001 bps so exact TP/SL thresholds trigger cleanly
    let pnl_bps = (raw_ratio * 10_000_000.0).round() / 1_000.0;

    if pnl_bps >= cfg.take_profit_bps {
        return ExitDecision {
            should_exit: true,
            exit_price: exit_px,
            use_taker: true,
            unrealized_bps: pnl_bps,
            reason: format!(
                "Take-profit hit ({:+.1} bps >= +{:.0} bps)",
                pnl_bps, cfg.take_profit_bps
            ),
        };
    }
    if pnl_bps <= -cfg.stop_loss_bps {
        return ExitDecision {
            should_exit: true,
            exit_price: exit_px,
            use_taker: true,
            unrealized_bps: pnl_bps,
            reason: format!(
                "Stop-loss hit ({:+.1} bps <= -{:.0} bps)",
                pnl_bps, cfg.stop_loss_bps
            ),
        };
    }

    // Auto Break-Even Stop: once a trade gets >= 70% of the way to Take Profit,
    // automatically move the stop to fee-cleared break-even so a near-miss TP never turns into a full SL loss!
    let be_arm_bps = cfg.take_profit_bps * 0.70;
    let be_floor_bps = (cfg.default_maker_fee_bps + cfg.default_taker_fee_bps + 2.0)
        .min(cfg.take_profit_bps * 0.45);
    if be_arm_bps > 0.0 && pos.best_favorable_bps >= be_arm_bps && pnl_bps <= be_floor_bps {
        return ExitDecision {
            should_exit: true,
            exit_price: exit_px,
            use_taker: true,
            unrealized_bps: pnl_bps,
            reason: format!(
                "Auto Break-Even Stop (peaked {:+.1} bps >= 70% TP, locked {:+.1} bps)",
                pos.best_favorable_bps, pnl_bps
            ),
        };
    }

    // Fee-aware profit-locking trailing stop: only arms and fires strictly above round-trip fees
    // so a winning trade never gets closed by the trailing stop at a net fee loss.
    let min_profitable_trail_bps = cfg.default_maker_fee_bps + cfg.default_taker_fee_bps + 4.0;
    let trail_arm = (cfg.take_profit_bps * 0.60).max(min_profitable_trail_bps + cfg.trailing_stop_bps);
    if cfg.trailing_stop_bps > 0.0
        && pos.best_favorable_bps >= trail_arm
        && pnl_bps >= min_profitable_trail_bps
        && (pos.best_favorable_bps - pnl_bps) >= cfg.trailing_stop_bps
    {
        return ExitDecision {
            should_exit: true,
            exit_price: exit_px,
            use_taker: true,
            unrealized_bps: pnl_bps,
            reason: format!(
                "Profit-lock trailing stop (peak {:+.1} -> {:+.1} bps)",
                pos.best_favorable_bps, pnl_bps
            ),
        };
    }

    // Smart max-hold time-stop: close stalled/losing trades at max_hold_seconds;
    // let strong winners ride in Overtime (up to 1.5x) with an automatic 6 bps Overtime Profit-Lock!
    if cfg.max_hold_seconds > 0 && pos.hold_seconds >= cfg.max_hold_seconds as f64 {
        let hard_cap = (cfg.max_hold_seconds as f64) * 1.5;
        let riding_winner = pnl_bps >= trail_arm && pos.hold_seconds < hard_cap;
        if riding_winner && (pos.best_favorable_bps - pnl_bps) >= 6.0 {
            return ExitDecision {
                should_exit: true,
                exit_price: exit_px,
                use_taker: true,
                unrealized_bps: pnl_bps,
                reason: format!(
                    "Overtime profit-lock (peak {:+.1} -> {:+.1} bps)",
                    pos.best_favorable_bps, pnl_bps
                ),
            };
        }
        if !riding_winner {
            return ExitDecision {
                should_exit: true,
                exit_price: exit_px,
                use_taker: true,
                unrealized_bps: pnl_bps,
                reason: format!(
                    "Max hold timer reached ({:.0}s / {}s, {:+.1} bps)",
                    pos.hold_seconds, cfg.max_hold_seconds, pnl_bps
                ),
            };
        }
    }

    ExitDecision {
        should_exit: false,
        exit_price: exit_px,
        use_taker: true,
        unrealized_bps: pnl_bps,
        reason: format!("Holding ({:+.1} bps)", pnl_bps),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kalshi::{BookLevel, ReferencePrice};

    #[test]
    fn triggers_confirmed_long_and_blocks_top_chase() {
        let cfg = Config::default();
        let mut tracker = MicrostructureTracker::new(100);
        let trades = vec![PerpTrade {
            count: "100".into(),
            taker_side: "bid".into(),
            ..Default::default()
        }];

        // Warm up 12 ticks with steady volatility and bullish oracle lead (Perp trading at discount to ref_price)
        let mut last_snap = MicrostructureSnapshot::default();
        let mut last_mkt = PerpMarket::default();
        for i in 0..12 {
            let mid = 4.7500 + if i % 2 == 0 { 0.0005 } else { 0.0018 } + (i as f64) * 0.0002;
            let ref_px = mid + 0.0022; // Oracle ahead of Kalshi Perp -> bullish negative basis (~-4.6 bps)
            last_mkt = PerpMarket {
                ticker: "KXBTCPERP".into(),
                status: "active".into(),
                minimum_quantity: "1.00".into(),
                leverage_estimate: 4.5,
                reference_price: Some(ReferencePrice {
                    price: format!("{:.4}", ref_px),
                    ts_ms: 1730000000000 + i * 300,
                }),
                ..Default::default()
            };
            let ob = Orderbook {
                ticker: "KXBTCPERP".into(),
                bids: vec![BookLevel { price: mid - 0.0001, qty: 400.0 }],
                asks: vec![BookLevel { price: mid + 0.0001, qty: 80.0 }],
                best_bid: mid - 0.0001,
                best_ask: mid + 0.0001,
                mid_price: mid,
                spread_bps: 0.42,
                ..Default::default()
            };
            last_snap = tracker.update(&last_mkt, &ob, &trades, 2.0, 12.0);
        }

        // Force neutral RSI/Z so we test clean confluence trigger
        last_snap.rsi14 = 55.0;
        last_snap.z_score = 0.5;
        let sig = evaluate_entry(&cfg, &last_mkt, &last_snap, 2.0, 12.0);
        assert!(sig.setup_triggered, "expected confirmed LONG, got: {}", sig.reason);
        assert_eq!(sig.action, "LONG");

        // Now verify anti-top-buying protection blocks blow-off exhaustion LONG!
        let mut overbought = last_snap.clone();
        overbought.rsi14 = 88.0;
        let blocked = evaluate_entry(&cfg, &last_mkt, &overbought, 2.0, 12.0);
        assert!(!blocked.setup_triggered);
        assert!(blocked.reason.contains("Blocked blow-off top"));

        // Verify exact TP hit
        let tp_mult = 1.0 + cfg.take_profit_bps / 10_000.0;
        let tp_snap = MicrostructureSnapshot {
            best_bid: 4.7500 * tp_mult,
            mid_price: 4.7500 * tp_mult,
            ..Default::default()
        };
        let exit = evaluate_position_exit(
            &cfg,
            &tp_snap,
            &ActivePositionView {
                ticker: "KXBTCPERP".into(),
                side: "LONG".into(),
                qty: 2.0,
                entry_price: 4.7500,
                best_favorable_bps: cfg.take_profit_bps,
                hold_seconds: 10.0,
            },
        );
        assert!(exit.should_exit);
    }
}
