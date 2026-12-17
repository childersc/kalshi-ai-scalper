use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionRecord {
    #[serde(default)]
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub mode: String,
    pub action: String, // OPEN, CLOSE
    pub order_id: String,
    pub client_order_id: String,
    pub ticker: String,
    pub side: String,      // LONG, SHORT
    pub book_side: String, // bid, ask
    pub style: String,     // MAKER, TAKER, SYNC
    pub qty: f64,
    pub price: f64,
    pub notional_usd: f64,
    pub leverage: f64,
    pub fee_usd: f64,
    pub ai_confidence: f64,
    pub ai_reason: String,
    pub trigger_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenPosition {
    pub id: String,
    pub mode: String,
    pub ticker: String,
    pub side: String, // LONG, SHORT
    pub qty: f64,
    pub entry_price: f64,
    pub notional_usd: f64,
    pub leverage: f64,
    pub margin_used_usd: f64,
    pub entry_fee_usd: f64,
    pub opened_at: DateTime<Utc>,
    pub current_mark_price: f64,
    pub unrealized_pnl_usd: f64,
    pub unrealized_bps: f64,
    pub best_favorable_bps: f64,
    pub ai_reason: String,
    pub trigger_reason: String,
    #[serde(default)]
    pub entry_equity_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedTrade {
    pub id: String,
    pub mode: String,
    pub ticker: String,
    pub side: String,
    pub qty: f64,
    pub entry_price: f64,
    pub exit_price: f64,
    pub move_bps: f64,
    pub gross_pnl_usd: f64,
    pub total_fees_usd: f64,
    pub net_pnl_usd: f64,
    pub roi_pct: f64,
    pub result: String, // WIN, LOSS, BREAKEVEN
    pub opened_at: DateTime<Utc>,
    pub closed_at: DateTime<Utc>,
    pub hold_seconds: f64,
    pub entry_reason: String,
    pub exit_reason: String,
    #[serde(default)]
    pub exit_style: String, // MAKER, TAKER, SYNC
    #[serde(default)]
    pub peak_bps: f64, // Maximum Favorable Excursion (MFE) reached while trade was open
    #[serde(default)]
    pub entry_equity_usd: f64, // Frozen account equity snapshot at trade entry
    #[serde(default)]
    pub equity_snapshot_usd: f64, // Frozen account equity snapshot at trade exit
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EquityPoint {
    pub ts_sec: f64,
    pub equity_usd: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PerformanceStats {
    pub starting_bankroll_usd: f64,
    pub available_cash_usd: f64,
    pub locked_margin_usd: f64,
    pub open_notional_usd: f64,
    pub unrealized_pnl_usd: f64,
    pub equity_usd: f64,
    pub realized_net_pnl_usd: f64,
    pub total_fees_usd: f64,
    pub daily_net_pnl_usd: f64,
    pub roi_pct: f64,
    pub total_trades: usize,
    pub wins: usize,
    pub losses: usize,
    pub breakevens: usize,
    pub win_rate_pct: f64,
    pub avg_win_usd: f64,
    pub avg_loss_usd: f64,
    pub avg_win_pct: f64,
    pub avg_loss_pct: f64,
    pub avg_peak_bps: f64,
    pub avg_loser_peak_bps: f64,
    pub profit_factor: f64,
    pub expectancy_usd: f64,
    pub max_drawdown_usd: f64,
    pub consecutive_losses: usize,
    pub current_streak: i64,
    pub equity_curve: Vec<EquityPoint>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct LedgerData {
    paper_starting_bankroll_usd: f64,
    paper_cash_usd: f64,
    #[serde(default)]
    live_equity_usd: f64,
    open_positions: HashMap<String, OpenPosition>,
    executions: Vec<ExecutionRecord>,
    closed_trades: Vec<ClosedTrade>,
    next_seq: u64,
}

#[derive(Clone)]
pub struct Ledger {
    path: PathBuf,
    inner: Arc<RwLock<LedgerData>>,
}

impl Ledger {
    pub fn load_or_create(data_dir: &Path, starting_bankroll_usd: f64) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join("perps_ledger.json");
        let mut data = LedgerData {
            paper_starting_bankroll_usd: starting_bankroll_usd,
            paper_cash_usd: starting_bankroll_usd,
            ..Default::default()
        };
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(parsed) = serde_json::from_slice::<LedgerData>(&bytes) {
                data = parsed;
            }
        }
        if data.paper_starting_bankroll_usd <= 0.0 {
            data.paper_starting_bankroll_usd = starting_bankroll_usd;
            data.paper_cash_usd = starting_bankroll_usd;
        }
        let ledger = Self {
            path,
            inner: Arc::new(RwLock::new(data)),
        };
        let _ = ledger.save();
        Ok(ledger)
    }

    pub fn set_live_equity(&self, equity_usd: f64) {
        if equity_usd > 0.0 && equity_usd.is_finite() {
            if let Ok(mut d) = self.inner.write() {
                d.live_equity_usd = equity_usd;
            }
        }
    }

    fn pos_key(mode: &str, ticker: &str) -> String {
        format!("{}:{}", mode.to_uppercase(), ticker.to_uppercase())
    }

    fn save(&self) -> Result<()> {
        let guard = self.inner.read().unwrap();
        let bytes = serde_json::to_vec_pretty(&*guard)?;
        drop(guard);
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn record_open(&self, mut rec: ExecutionRecord) -> Result<OpenPosition> {
        let pos = {
            let mut d = self.inner.write().unwrap();
            d.next_seq += 1;
            let seq = d.next_seq;
            if rec.id.is_empty() {
                rec.id = format!("EX-{}", seq);
            }
            if rec.leverage < 1.0 {
                rec.leverage = 1.0;
            }
            rec.action = "OPEN".into();
            rec.notional_usd = round6(rec.qty * rec.price);
            let margin_needed = round6(rec.notional_usd / rec.leverage);
            let key = Self::pos_key(&rec.mode, &rec.ticker);

            if rec.mode.eq_ignore_ascii_case("PAPER") {
                d.paper_cash_usd = round6((d.paper_cash_usd - margin_needed - rec.fee_usd).max(0.0));
            }

            let pos = if let Some(existing) = d.open_positions.get_mut(&key) {
                if existing.side == rec.side {
                    let new_qty = round6(existing.qty + rec.qty);
                    let new_entry = round6(
                        (existing.entry_price * existing.qty + rec.price * rec.qty) / new_qty,
                    );
                    existing.qty = new_qty;
                    existing.entry_price = new_entry;
                    existing.notional_usd = round6(new_qty * new_entry);
                    existing.margin_used_usd = round6(existing.margin_used_usd + margin_needed);
                    existing.entry_fee_usd = round6(existing.entry_fee_usd + rec.fee_usd);
                    existing.clone()
                } else {
                    OpenPosition {
                        id: format!("POS-{}", seq),
                        mode: rec.mode.clone(),
                        ticker: rec.ticker.clone(),
                        side: rec.side.clone(),
                        qty: rec.qty,
                        entry_price: rec.price,
                        notional_usd: rec.notional_usd,
                        leverage: rec.leverage,
                        margin_used_usd: margin_needed,
                        entry_fee_usd: rec.fee_usd,
                        opened_at: rec.timestamp,
                        current_mark_price: rec.price,
                        unrealized_pnl_usd: -rec.fee_usd,
                        unrealized_bps: 0.0,
                        best_favorable_bps: 0.0,
                        ai_reason: rec.ai_reason.clone(),
                        trigger_reason: rec.trigger_reason.clone(),
                        entry_equity_usd: if rec.mode == "PAPER" {
                            round6(d.paper_cash_usd + margin_needed)
                        } else {
                            d.live_equity_usd
                        },
                    }
                }
            } else {
                OpenPosition {
                    id: format!("POS-{}", seq),
                    mode: rec.mode.clone(),
                    ticker: rec.ticker.clone(),
                    side: rec.side.clone(),
                    qty: rec.qty,
                    entry_price: rec.price,
                    notional_usd: rec.notional_usd,
                    leverage: rec.leverage,
                    margin_used_usd: margin_needed,
                    entry_fee_usd: rec.fee_usd,
                    opened_at: rec.timestamp,
                    current_mark_price: rec.price,
                    unrealized_pnl_usd: -rec.fee_usd,
                    unrealized_bps: 0.0,
                    best_favorable_bps: 0.0,
                    ai_reason: rec.ai_reason.clone(),
                    trigger_reason: rec.trigger_reason.clone(),
                    entry_equity_usd: if rec.mode == "PAPER" {
                        round6(d.paper_cash_usd + margin_needed)
                    } else {
                        d.live_equity_usd
                    },
                }
            };
            d.open_positions.insert(key, pos.clone());
            d.executions.insert(0, rec);
            if d.executions.len() > 500 {
                d.executions.truncate(500);
            }
            pos
        };
        let _ = self.save();
        Ok(pos)
    }

    pub fn record_close(&self, mut rec: ExecutionRecord) -> Result<ClosedTrade> {
        let closed = {
            let mut d = self.inner.write().unwrap();
            let key = Self::pos_key(&rec.mode, &rec.ticker);
            let pos = d
                .open_positions
                .remove(&key)
                .ok_or_else(|| anyhow!("no open position for {}", key))?;

            d.next_seq += 1;
            let seq = d.next_seq;
            if rec.id.is_empty() {
                rec.id = format!("EX-{}", seq);
            }
            rec.action = "CLOSE".into();
            let close_qty = if rec.qty > 0.0 && rec.qty < pos.qty {
                rec.qty
            } else {
                pos.qty
            };
            rec.qty = close_qty;
            rec.notional_usd = round6(close_qty * rec.price);
            rec.leverage = pos.leverage;

            let ratio = close_qty / pos.qty.max(1e-9);
            let entry_fee_part = round6(pos.entry_fee_usd * ratio);
            let margin_part = round6(pos.margin_used_usd * ratio);

            let gross = if pos.side == "LONG" {
                round6((rec.price - pos.entry_price) * close_qty)
            } else {
                round6((pos.entry_price - rec.price) * close_qty)
            };
            let total_fees = round6(entry_fee_part + rec.fee_usd);
            let net = round6(gross - total_fees);
            let move_bps = if pos.entry_price > 0.0 {
                let raw = if pos.side == "LONG" {
                    (rec.price - pos.entry_price) / pos.entry_price
                } else {
                    (pos.entry_price - rec.price) / pos.entry_price
                };
                (raw * 100_000.0).round() / 10.0
            } else {
                0.0
            };
            let roi_pct = if margin_part > 0.0 {
                (net / margin_part) * 100.0
            } else {
                0.0
            };
            let result = if net > 0.00005 {
                "WIN"
            } else if net < -0.00005 {
                "LOSS"
            } else {
                "BREAKEVEN"
            }
            .to_string();

            if rec.mode.eq_ignore_ascii_case("PAPER") {
                d.paper_cash_usd = round6((d.paper_cash_usd + margin_part + gross - rec.fee_usd).max(0.0));
            }

            // Handle partial fill remainder if any
            let rem_qty = round6(pos.qty - close_qty);
            if rem_qty > 0.0001 {
                let mut rem = pos.clone();
                rem.qty = rem_qty;
                rem.notional_usd = round6(rem_qty * pos.entry_price);
                rem.margin_used_usd = round6(pos.margin_used_usd - margin_part);
                rem.entry_fee_usd = round6(pos.entry_fee_usd - entry_fee_part);
                d.open_positions.insert(key, rem);
            }

            let eq_snap = if rec.mode == "PAPER" {
                let locked: f64 = d
                    .open_positions
                    .values()
                    .filter(|p| p.mode == "PAPER")
                    .map(|p| p.margin_used_usd)
                    .sum();
                round6(d.paper_cash_usd + locked)
            } else if d.live_equity_usd > 0.0 {
                round6(d.live_equity_usd)
            } else if pos.entry_equity_usd > 0.0 {
                round6(pos.entry_equity_usd + net)
            } else {
                0.0
            };
            let hold_sec = (rec.timestamp - pos.opened_at).num_milliseconds() as f64 / 1000.0;
            let closed = ClosedTrade {
                id: format!("TR-{}", seq),
                mode: rec.mode.clone(),
                ticker: pos.ticker.clone(),
                side: pos.side.clone(),
                qty: close_qty,
                entry_price: pos.entry_price,
                exit_price: rec.price,
                move_bps,
                gross_pnl_usd: gross,
                total_fees_usd: total_fees,
                net_pnl_usd: net,
                roi_pct,
                result,
                opened_at: pos.opened_at,
                closed_at: rec.timestamp,
                hold_seconds: hold_sec.max(0.0),
                entry_reason: pos.trigger_reason.clone(),
                exit_reason: rec.trigger_reason.clone(),
                exit_style: rec.style.clone(),
                peak_bps: pos.best_favorable_bps.max(move_bps).max(0.0),
                entry_equity_usd: pos.entry_equity_usd,
                equity_snapshot_usd: eq_snap,
            };

            d.closed_trades.insert(0, closed.clone());
            if d.closed_trades.len() > 500 {
                d.closed_trades.truncate(500);
            }
            d.executions.insert(0, rec);
            if d.executions.len() > 500 {
                d.executions.truncate(500);
            }
            closed
        };
        let _ = self.save();
        Ok(closed)
    }

    pub fn update_mark(
        &self,
        mode: &str,
        ticker: &str,
        best_bid: f64,
        best_ask: f64,
        mid: f64,
    ) -> Option<OpenPosition> {
        let mut d = self.inner.write().unwrap();
        let key = Self::pos_key(mode, ticker);
        let pos = d.open_positions.get_mut(&key)?;
        let mark = if pos.side == "LONG" {
            if best_bid > 0.0 { best_bid } else { mid }
        } else if best_ask > 0.0 {
            best_ask
        } else {
            mid
        };
        if mark <= 0.0 || pos.entry_price <= 0.0 {
            return Some(pos.clone());
        }
        pos.current_mark_price = mark;
        let gross = if pos.side == "LONG" {
            (mark - pos.entry_price) * pos.qty
        } else {
            (pos.entry_price - mark) * pos.qty
        };
        pos.unrealized_pnl_usd = round6(gross - pos.entry_fee_usd);
        let raw_bps = if pos.side == "LONG" {
            ((mark - pos.entry_price) / pos.entry_price) * 10_000.0
        } else {
            ((pos.entry_price - mark) / pos.entry_price) * 10_000.0
        };
        pos.unrealized_bps = (raw_bps * 100.0).round() / 100.0;
        if pos.unrealized_bps > pos.best_favorable_bps {
            pos.best_favorable_bps = pos.unrealized_bps;
        }
        Some(pos.clone())
    }

    pub fn get_position(&self, mode: &str, ticker: &str) -> Option<OpenPosition> {
        let d = self.inner.read().unwrap();
        d.open_positions.get(&Self::pos_key(mode, ticker)).cloned()
    }

    pub fn open_positions(&self, mode: &str) -> Vec<OpenPosition> {
        let d = self.inner.read().unwrap();
        let mut list: Vec<OpenPosition> = d
            .open_positions
            .values()
            .filter(|p| p.mode.eq_ignore_ascii_case(mode) && p.qty > 0.0)
            .cloned()
            .collect();
        list.sort_by(|a, b| a.opened_at.cmp(&b.opened_at));
        list
    }

    pub fn recent_executions(&self, mode: &str, limit: usize) -> Vec<ExecutionRecord> {
        let d = self.inner.read().unwrap();
        d.executions
            .iter()
            .filter(|e| e.mode.eq_ignore_ascii_case(mode))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn recent_closed_trades(&self, mode: &str, limit: usize) -> Vec<ClosedTrade> {
        let d = self.inner.read().unwrap();
        d.closed_trades
            .iter()
            .filter(|t| t.mode.eq_ignore_ascii_case(mode))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn reset_paper(&self, bankroll_usd: f64) -> Result<()> {
        let bankroll = if bankroll_usd > 0.0 { bankroll_usd } else { 12.0 };
        {
            let mut d = self.inner.write().unwrap();
            d.paper_starting_bankroll_usd = bankroll;
            d.paper_cash_usd = bankroll;
            d.open_positions
                .retain(|_, p| !p.mode.eq_ignore_ascii_case("PAPER"));
            d.closed_trades
                .retain(|t| !t.mode.eq_ignore_ascii_case("PAPER"));
            d.executions
                .retain(|e| !e.mode.eq_ignore_ascii_case("PAPER"));
        }
        self.save()
    }

    pub fn export_csv(&self, mode: &str) -> String {
        let trades = self.recent_closed_trades(mode, 500);
        let mut out = String::from(
            "id,mode,ticker,side,qty,entry_price,exit_price,move_bps,hold_sec,gross_pnl_usd,fees_usd,net_pnl_usd,result,exit_reason\n",
        );
        for t in trades {
            let reason = t.exit_reason.replace('"', "'");
            out.push_str(&format!(
                "{},{},{},{},{:.2},{:.4},{:.4},{:.2},{:.1},{:.6},{:.6},{:.6},{},\"{}\"\n",
                t.id,
                t.mode,
                t.ticker,
                t.side,
                t.qty,
                t.entry_price,
                t.exit_price,
                t.move_bps,
                t.hold_seconds,
                t.gross_pnl_usd,
                t.total_fees_usd,
                t.net_pnl_usd,
                t.result,
                reason
            ));
        }
        out
    }

    pub fn stats(
        &self,
        mode: &str,
        starting_bankroll_usd: f64,
        live_cash_override: Option<f64>,
        live_equity_override: Option<f64>,
    ) -> PerformanceStats {
        let d = self.inner.read().unwrap();
        let start_bal = if mode.eq_ignore_ascii_case("PAPER") && d.paper_starting_bankroll_usd > 0.0
        {
            d.paper_starting_bankroll_usd
        } else {
            starting_bankroll_usd
        };

        let mut locked_margin = 0.0;
        let mut open_notional = 0.0;
        let mut unreal_pnl = 0.0;
        for p in d.open_positions.values() {
            if p.mode.eq_ignore_ascii_case(mode) {
                locked_margin += p.margin_used_usd;
                open_notional += p.notional_usd;
                unreal_pnl += p.unrealized_pnl_usd;
            }
        }

        let trades: Vec<&ClosedTrade> = d
            .closed_trades
            .iter()
            .filter(|t| t.mode.eq_ignore_ascii_case(mode))
            .collect();

        let today = Utc::now().date_naive();
        let mut wins = 0usize;
        let mut losses = 0usize;
        let mut breakevens = 0usize;
        let mut gross_wins = 0.0;
        let mut gross_losses = 0.0;
        let mut sum_win_pct = 0.0;
        let mut sum_loss_pct = 0.0;
        let mut realized_net = 0.0;
        let mut total_fees = 0.0;
        let mut daily_net = 0.0;

        for t in &trades {
            realized_net += t.net_pnl_usd;
            total_fees += t.total_fees_usd;
            if t.closed_at.date_naive() == today {
                daily_net += t.net_pnl_usd;
            }
            let notional = (t.entry_price * t.qty).abs();
            let ret_pct = if notional > 1e-6 {
                (t.net_pnl_usd / notional) * 100.0
            } else {
                t.move_bps / 100.0
            };
            match t.result.as_str() {
                "WIN" => {
                    wins += 1;
                    gross_wins += t.net_pnl_usd;
                    sum_win_pct += ret_pct;
                }
                "LOSS" => {
                    losses += 1;
                    gross_losses += -t.net_pnl_usd;
                    sum_loss_pct += ret_pct.abs();
                }
                _ => breakevens += 1,
            }
        }

        // Streak & consecutive losses (trades stored newest-first)
        let mut consec_losses = 0usize;
        for t in &trades {
            if t.result == "LOSS" {
                consec_losses += 1;
            } else {
                break;
            }
        }
        let mut current_streak = 0i64;
        if let Some(first) = trades.first() {
            let dir: i64 = match first.result.as_str() {
                "WIN" => 1,
                "LOSS" => -1,
                _ => 0,
            };
            if dir != 0 {
                for t in &trades {
                    if t.result == first.result {
                        current_streak += dir;
                    } else {
                        break;
                    }
                }
            }
        }

        // Equity curve & Max Drawdown (oldest -> newest)
        let mut eq = start_bal;
        let mut peak = start_bal;
        let mut max_dd = 0.0f64;
        let mut curve = Vec::with_capacity(trades.len() + 2);
        let base_ts = trades
            .last()
            .map(|t| t.opened_at.timestamp() as f64)
            .unwrap_or_else(|| Utc::now().timestamp() as f64);
        curve.push(EquityPoint {
            ts_sec: base_ts,
            equity_usd: round6(eq),
        });
        for t in trades.iter().rev() {
            eq += t.net_pnl_usd;
            if eq > peak {
                peak = eq;
            }
            let dd = peak - eq;
            if dd > max_dd {
                max_dd = dd;
            }
            curve.push(EquityPoint {
                ts_sec: t.closed_at.timestamp() as f64,
                equity_usd: round6(eq),
            });
        }

        let avail_cash = if mode.eq_ignore_ascii_case("PAPER") {
            d.paper_cash_usd
        } else {
            live_cash_override.unwrap_or(start_bal)
        };
        let equity = if mode.eq_ignore_ascii_case("PAPER") {
            round6(d.paper_cash_usd + locked_margin + unreal_pnl)
        } else {
            live_equity_override.unwrap_or(round6(avail_cash + locked_margin + unreal_pnl))
        };
        if curve.len() == 1 || (curve.last().map(|p| p.equity_usd).unwrap_or(0.0) - equity).abs() > 1e-6 {
            curve.push(EquityPoint {
                ts_sec: Utc::now().timestamp() as f64,
                equity_usd: equity,
            });
        }

        let total_trades = trades.len();
        let win_rate_pct = if total_trades > 0 {
            (wins as f64 / total_trades as f64) * 100.0
        } else {
            0.0
        };
        let mut sum_peak_bps = 0.0;
        let mut peak_count = 0usize;
        let mut sum_loser_peak_bps = 0.0;
        let mut loser_peak_count = 0usize;
        for t in &trades {
            let pk = if t.peak_bps > 0.0 { t.peak_bps } else { t.move_bps.max(0.0) };
            sum_peak_bps += pk;
            peak_count += 1;
            if t.result == "LOSS" {
                sum_loser_peak_bps += pk;
                loser_peak_count += 1;
            }
        }
        let avg_peak_bps = if peak_count > 0 { sum_peak_bps / peak_count as f64 } else { 0.0 };
        let avg_loser_peak_bps = if loser_peak_count > 0 { sum_loser_peak_bps / loser_peak_count as f64 } else { 0.0 };

        let avg_win = if wins > 0 { gross_wins / wins as f64 } else { 0.0 };
        let avg_loss = if losses > 0 { gross_losses / losses as f64 } else { 0.0 };
        let avg_win_pct = if wins > 0 { sum_win_pct / wins as f64 } else { 0.0 };
        let avg_loss_pct = if losses > 0 { sum_loss_pct / losses as f64 } else { 0.0 };
        let pf = if gross_losses > 1e-9 {
            gross_wins / gross_losses
        } else if gross_wins > 0.0 {
            99.0
        } else {
            0.0
        };
        let expectancy = if total_trades > 0 {
            realized_net / total_trades as f64
        } else {
            0.0
        };
        let roi_pct = if start_bal > 0.0 {
            ((equity - start_bal) / start_bal) * 100.0
        } else {
            0.0
        };

        PerformanceStats {
            starting_bankroll_usd: start_bal,
            available_cash_usd: round6(avail_cash),
            locked_margin_usd: round6(locked_margin),
            open_notional_usd: round6(open_notional),
            unrealized_pnl_usd: round6(unreal_pnl),
            equity_usd: round6(equity),
            realized_net_pnl_usd: round6(realized_net),
            total_fees_usd: round6(total_fees),
            daily_net_pnl_usd: round6(daily_net),
            roi_pct,
            total_trades,
            wins,
            losses,
            breakevens,
            win_rate_pct,
            avg_win_usd: avg_win,
            avg_loss_usd: avg_loss,
            avg_win_pct,
            avg_loss_pct,
            avg_peak_bps,
            avg_loser_peak_bps,
            profit_factor: pf,
            expectancy_usd: expectancy,
            max_drawdown_usd: round6(max_dd),
            consecutive_losses: consec_losses,
            current_streak,
            equity_curve: curve,
        }
    }
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_wins_losses_and_persists() {
        let dir = std::env::temp_dir().join(format!("kalshi_ledger_test_{}", uuid::Uuid::new_v4()));
        let l = Ledger::load_or_create(&dir, 12.0).unwrap();
        let now = Utc::now();
        l.record_open(ExecutionRecord {
            id: String::new(),
            timestamp: now,
            mode: "PAPER".into(),
            action: "OPEN".into(),
            order_id: "o1".into(),
            client_order_id: "c1".into(),
            ticker: "KXBTCPERP".into(),
            side: "LONG".into(),
            book_side: "bid".into(),
            style: "TAKER".into(),
            qty: 2.0,
            price: 4.75,
            notional_usd: 9.50,
            leverage: 3.0,
            fee_usd: 0.0114,
            ai_confidence: 0.8,
            ai_reason: "test".into(),
            trigger_reason: "test".into(),
        })
        .unwrap();

        let closed = l
            .record_close(ExecutionRecord {
                id: String::new(),
                timestamp: Utc::now(),
                mode: "PAPER".into(),
                action: "CLOSE".into(),
                order_id: "o2".into(),
                client_order_id: "c2".into(),
                ticker: "KXBTCPERP".into(),
                side: "LONG".into(),
                book_side: "ask".into(),
                style: "TAKER".into(),
                qty: 2.0,
                price: 4.80,
                notional_usd: 9.60,
                leverage: 3.0,
                fee_usd: 0.0115,
                ai_confidence: 0.0,
                ai_reason: String::new(),
                trigger_reason: "TP".into(),
            })
            .unwrap();
        assert_eq!(closed.result, "WIN");
        assert!(closed.net_pnl_usd > 0.07);

        let l2 = Ledger::load_or_create(&dir, 12.0).unwrap();
        let stats = l2.stats("PAPER", 12.0, None, None);
        assert_eq!(stats.wins, 1);
        assert_eq!(stats.losses, 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
