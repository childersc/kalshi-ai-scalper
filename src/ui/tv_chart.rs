use crate::engine::AppSnapshot;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_plot::{
    HLine, Legend, Line, LineStyle, MarkerShape, Plot, PlotPoint, PlotPoints, Points, Polygon, Text,
};

const TV_BULL: Color32 = Color32::from_rgb(38, 166, 154); // TradingView teal-green
const TV_BEAR: Color32 = Color32::from_rgb(239, 83, 80); // TradingView coral-red
const TV_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
const TV_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const TV_PURPLE: Color32 = Color32::from_rgb(168, 85, 247);
const TV_MUTED: Color32 = Color32::from_rgb(142, 158, 182);
const TV_BG_CARD: Color32 = Color32::from_rgb(22, 30, 46);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChartTimeframe {
    S5,
    S15,
    S30,
    M1,
    M5,
}

impl ChartTimeframe {
    pub fn secs(self) -> f64 {
        match self {
            ChartTimeframe::S5 => 5.0,
            ChartTimeframe::S15 => 15.0,
            ChartTimeframe::S30 => 30.0,
            ChartTimeframe::M1 => 60.0,
            ChartTimeframe::M5 => 300.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChartTimeframe::S5 => "5s",
            ChartTimeframe::S15 => "15s",
            ChartTimeframe::S30 => "30s",
            ChartTimeframe::M1 => "1m",
            ChartTimeframe::M5 => "5m",
        }
    }
}

pub struct TvChartState {
    pub timeframe: ChartTimeframe,
    pub candlestick_mode: bool,
    pub show_ema: bool,
    pub show_vwap: bool,
    pub show_setups: bool,
}

impl Default for TvChartState {
    fn default() -> Self {
        Self {
            timeframe: ChartTimeframe::S15,
            candlestick_mode: true,
            show_ema: true,
            show_vwap: true,
            show_setups: true,
        }
    }
}

#[derive(Clone)]
struct Candle {
    x_center: f64,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

fn aggregate_candles(snap: &AppSnapshot, t0: f64, tf_secs: f64) -> Vec<Candle> {
    let mut candles: Vec<Candle> = Vec::new();
    let mut cur_bucket: i64 = -1;

    for tick in &snap.price_history {
        if tick.mid <= 0.0 {
            continue;
        }
        let rel = (tick.ts_sec - t0).max(0.0);
        let bucket = (rel / tf_secs).floor() as i64;
        if bucket != cur_bucket {
            cur_bucket = bucket;
            let x_center = (bucket as f64 + 0.5) * tf_secs;
            candles.push(Candle {
                x_center,
                open: tick.mid,
                high: tick.mid,
                low: tick.mid,
                close: tick.mid,
            });
        } else if let Some(c) = candles.last_mut() {
            if tick.mid > c.high {
                c.high = tick.mid;
            }
            if tick.mid < c.low {
                c.low = tick.mid;
            }
            c.close = tick.mid;
        }
    }
    candles
}

fn compute_ema(candles: &[Candle], period: usize) -> Vec<[f64; 2]> {
    if candles.is_empty() {
        return Vec::new();
    }
    let k = 2.0 / (period as f64 + 1.0);
    let mut ema = candles[0].close;
    let mut out = Vec::with_capacity(candles.len());
    for c in candles {
        ema = c.close * k + ema * (1.0 - k);
        out.push([c.x_center, ema]);
    }
    out
}

fn compute_vwap(candles: &[Candle]) -> Vec<[f64; 2]> {
    let mut cum_tp = 0.0;
    let mut out = Vec::with_capacity(candles.len());
    for (i, c) in candles.iter().enumerate() {
        let typical = (c.high + c.low + c.close) / 3.0;
        cum_tp += typical;
        out.push([c.x_center, cum_tp / (i + 1) as f64]);
    }
    out
}

pub fn render_tv_chart(
    ui: &mut egui::Ui,
    snap: &AppSnapshot,
    state: &mut TvChartState,
    chart_h: f32,
) {
    let t0 = snap.price_history.first().map(|p| p.ts_sec).unwrap_or(0.0);
    let t_last = snap
        .price_history
        .last()
        .map(|p| (p.ts_sec - t0).max(0.0))
        .unwrap_or(0.0);
    let tf_secs = state.timeframe.secs();
    let candles = aggregate_candles(snap, t0, tf_secs);

    // --- TRADINGVIEW-STYLE CHART TOOLBAR ---
    ui.horizontal_wrapped(|ui| {
        for tf in [
            ChartTimeframe::S5,
            ChartTimeframe::S15,
            ChartTimeframe::S30,
            ChartTimeframe::M1,
            ChartTimeframe::M5,
        ] {
            let active = state.timeframe == tf;
            let btn = egui::Button::new(
                RichText::new(tf.label())
                    .small()
                    .strong()
                    .color(if active { Color32::BLACK } else { TV_MUTED }),
            )
            .fill(if active { TV_CYAN } else { TV_BG_CARD });
            if ui.add(btn).clicked() {
                state.timeframe = tf;
            }
        }

        ui.separator();

        let mode_btn = egui::Button::new(
            RichText::new(if state.candlestick_mode {
                "🕯 Candles"
            } else {
                "📈 Line"
            })
            .small()
            .strong()
            .color(Color32::WHITE),
        )
        .fill(TV_BG_CARD);
        if ui.add(mode_btn).clicked() {
            state.candlestick_mode = !state.candlestick_mode;
        }

        let ema_btn = egui::Button::new(
            RichText::new("EMA 9/21")
                .small()
                .color(if state.show_ema { TV_CYAN } else { TV_MUTED }),
        )
        .fill(if state.show_ema {
            Color32::from_rgb(18, 42, 62)
        } else {
            TV_BG_CARD
        });
        if ui.add(ema_btn).clicked() {
            state.show_ema = !state.show_ema;
        }

        let vwap_btn = egui::Button::new(
            RichText::new("VWAP")
                .small()
                .color(if state.show_vwap { TV_PURPLE } else { TV_MUTED }),
        )
        .fill(if state.show_vwap {
            Color32::from_rgb(38, 24, 58)
        } else {
            TV_BG_CARD
        });
        if ui.add(vwap_btn).clicked() {
            state.show_vwap = !state.show_vwap;
        }

        let setups_btn = egui::Button::new(
            RichText::new("⚡ Setups & Trades")
                .small()
                .color(if state.show_setups { TV_AMBER } else { TV_MUTED }),
        )
        .fill(if state.show_setups {
            Color32::from_rgb(50, 38, 16)
        } else {
            TV_BG_CARD
        });
        if ui.add(setups_btn).clicked() {
            state.show_setups = !state.show_setups;
        }

        // Live OHLC readout on right side of toolbar
        if let Some(c) = candles.last() {
            let pct = if c.open > 0.0 {
                ((c.close - c.open) / c.open) * 100.0
            } else {
                0.0
            };
            let col = if c.close >= c.open { TV_BULL } else { TV_BEAR };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "O:{:.4}  H:{:.4}  L:{:.4}  C:{:.4} ({:+.2}%)",
                        c.open, c.high, c.low, c.close, pct
                    ))
                    .small()
                    .monospace()
                    .color(col),
                );
            });
        }
    });

    ui.add_space(3.0);

    let active_pos = snap
        .open_positions
        .iter()
        .find(|p| p.ticker.eq_ignore_ascii_case(&snap.config.active_ticker));

    let pending_ord = snap
        .pending_orders
        .iter()
        .find(|o| o.ticker.eq_ignore_ascii_case(&snap.config.active_ticker));

    let plot_h = (chart_h - 26.0).max(175.0);

    // Compute natural Y-axis bounds with breathing room so the chart is never overly zoomed in
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for c in &candles {
        if c.low < min_y {
            min_y = c.low;
        }
        if c.high > max_y {
            max_y = c.high;
        }
    }
    if let Some(pos) = active_pos {
        if pos.entry_price > 0.0 {
            min_y = min_y.min(pos.entry_price);
            max_y = max_y.max(pos.entry_price);
        }
    }
    let has_y = min_y.is_finite() && max_y.is_finite() && max_y > 0.0;
    let y_pad = if has_y {
        let mid_y = (min_y + max_y) * 0.5;
        ((max_y - min_y) * 0.30).max(mid_y * 0.0012)
    } else {
        0.0
    };

    // Always show at least ~45 candle slots wide so candles stay slender and readable
    let x_min = (t_last - tf_secs * 35.0).min(0.0);
    let x_max = (t_last + tf_secs * 10.0).max(tf_secs * 45.0);

    let mut plot = Plot::new("tv_native_candlestick_plot")
        .height(plot_h)
        .legend(Legend::default())
        .x_axis_label(format!("Time ({} candles)", state.timeframe.label()))
        .y_axis_label("Price ($)")
        .include_x(x_min)
        .include_x(x_max);
    if has_y {
        plot = plot.include_y(min_y - y_pad).include_y(max_y + y_pad);
    }

    plot.show(ui, |plot_ui| {
            // 1. CANDLESTICKS OR LINE MODE
            if state.candlestick_mode && !candles.is_empty() {
                let half_w = tf_secs * 0.36;
                for c in &candles {
                    let is_bull = c.close >= c.open;
                    let col = if is_bull { TV_BULL } else { TV_BEAR };

                    // Wick (High to Low)
                    plot_ui.line(
                        Line::new(PlotPoints::from(vec![
                            [c.x_center, c.low],
                            [c.x_center, c.high],
                        ]))
                        .color(col)
                        .width(1.3),
                    );

                    // Body (Open to Close)
                    let top = c.open.max(c.close);
                    let mut bot = c.open.min(c.close);
                    if (top - bot).abs() < 1e-8 {
                        bot = top - (top * 0.00004).max(1e-6);
                    }
                    let poly = Polygon::new(PlotPoints::from(vec![
                        [c.x_center - half_w, bot],
                        [c.x_center + half_w, bot],
                        [c.x_center + half_w, top],
                        [c.x_center - half_w, top],
                    ]))
                    .fill_color(Color32::from_rgba_unmultiplied(
                        col.r(),
                        col.g(),
                        col.b(),
                        215,
                    ))
                    .stroke(Stroke::new(1.0, col));
                    plot_ui.polygon(poly);
                }
            } else {
                let mid_pts: PlotPoints = snap
                    .price_history
                    .iter()
                    .map(|p| [p.ts_sec - t0, p.mid])
                    .collect();
                let bid_pts: PlotPoints = snap
                    .price_history
                    .iter()
                    .filter(|p| p.bid > 0.0)
                    .map(|p| [p.ts_sec - t0, p.bid])
                    .collect();
                let ask_pts: PlotPoints = snap
                    .price_history
                    .iter()
                    .filter(|p| p.ask > 0.0)
                    .map(|p| [p.ts_sec - t0, p.ask])
                    .collect();
                plot_ui.line(Line::new(mid_pts).name("Mid").color(TV_CYAN).width(2.0));
                plot_ui.line(Line::new(bid_pts).name("Bid").color(TV_BULL).width(1.1));
                plot_ui.line(Line::new(ask_pts).name("Ask").color(TV_BEAR).width(1.1));
            }

            // 2. INDICATORS: EMA 9 / EMA 21 / VWAP
            if state.show_ema && candles.len() >= 2 {
                let ema9 = compute_ema(&candles, 9);
                let ema21 = compute_ema(&candles, 21);
                plot_ui.line(
                    Line::new(PlotPoints::from(ema9))
                        .name("EMA 9")
                        .color(TV_CYAN)
                        .width(1.6),
                );
                plot_ui.line(
                    Line::new(PlotPoints::from(ema21))
                        .name("EMA 21")
                        .color(TV_AMBER)
                        .width(1.6),
                );
            }

            if state.show_vwap && candles.len() >= 2 {
                let vwap = compute_vwap(&candles);
                plot_ui.line(
                    Line::new(PlotPoints::from(vwap))
                        .name("VWAP")
                        .color(TV_PURPLE)
                        .style(LineStyle::dashed_dense())
                        .width(1.4),
                );
            }

            // 3. BOT SETUPS, ACTIVE POSITION ZONES & HISTORICAL TRADES
            if state.show_setups {
                let x_right = (t_last + tf_secs * 2.0).max(tf_secs * 4.0);

                // Active Position TP/SL Shaded Zones + Entry/TP/SL Lines + Marker
                if let Some(pos) = active_pos {
                    let entry_x = ((pos.opened_at.timestamp() as f64) - t0).clamp(0.0, t_last);
                    let is_long = pos.side.eq_ignore_ascii_case("LONG");
                    let tp_price = if is_long {
                        pos.entry_price * (1.0 + snap.config.take_profit_bps / 10_000.0)
                    } else {
                        pos.entry_price * (1.0 - snap.config.take_profit_bps / 10_000.0)
                    };
                    let sl_price = if is_long {
                        pos.entry_price * (1.0 - snap.config.stop_loss_bps / 10_000.0)
                    } else {
                        pos.entry_price * (1.0 + snap.config.stop_loss_bps / 10_000.0)
                    };

                    // Shaded Take-Profit Zone
                    if tp_price > 0.0 {
                        let tp_poly = Polygon::new(PlotPoints::from(vec![
                            [entry_x, pos.entry_price],
                            [x_right, pos.entry_price],
                            [x_right, tp_price],
                            [entry_x, tp_price],
                        ]))
                        .fill_color(Color32::from_rgba_unmultiplied(38, 166, 154, 28))
                        .stroke(Stroke::NONE);
                        plot_ui.polygon(tp_poly);
                        plot_ui.hline(
                            HLine::new(tp_price)
                                .name(format!("TP ${:.4}", tp_price))
                                .color(TV_BULL)
                                .style(LineStyle::dashed_dense())
                                .width(1.5),
                        );
                    }

                    // Shaded Stop-Loss Zone
                    if sl_price > 0.0 {
                        let sl_poly = Polygon::new(PlotPoints::from(vec![
                            [entry_x, pos.entry_price],
                            [x_right, pos.entry_price],
                            [x_right, sl_price],
                            [entry_x, sl_price],
                        ]))
                        .fill_color(Color32::from_rgba_unmultiplied(239, 83, 80, 28))
                        .stroke(Stroke::NONE);
                        plot_ui.polygon(sl_poly);
                        plot_ui.hline(
                            HLine::new(sl_price)
                                .name(format!("SL ${:.4}", sl_price))
                                .color(TV_BEAR)
                                .style(LineStyle::dashed_dense())
                                .width(1.5),
                        );
                    }

                    // Entry Line & Marker
                    plot_ui.hline(
                        HLine::new(pos.entry_price)
                            .name(format!("Entry {} ${:.4}", pos.side, pos.entry_price))
                            .color(TV_AMBER)
                            .width(1.8),
                    );

                    let marker_shape = if is_long {
                        MarkerShape::Up
                    } else {
                        MarkerShape::Down
                    };
                    let marker_col = if is_long { TV_BULL } else { TV_BEAR };
                    plot_ui.points(
                        Points::new(vec![[entry_x, pos.entry_price]])
                            .name(format!("Active {} Entry", pos.side))
                            .shape(marker_shape)
                            .radius(7.0)
                            .color(marker_col),
                    );
                    plot_ui.text(
                        Text::new(
                            PlotPoint::new(entry_x, pos.entry_price),
                            RichText::new(format!(
                                "{} {} ({:+.1}b)",
                                if is_long { "▲ LONG" } else { "▼ SHORT" },
                                pos.qty,
                                pos.unrealized_bps
                            ))
                            .small()
                            .strong()
                            .color(marker_col),
                        ),
                    );
                }

                // Pending Maker Entry Line
                if let Some(po) = pending_ord {
                    if po.price > 0.0 {
                        plot_ui.hline(
                            HLine::new(po.price)
                                .name(format!("⏳ Limit {} ${:.4}", po.side, po.price))
                                .color(TV_CYAN)
                                .style(LineStyle::dotted_dense())
                                .width(1.5),
                        );
                    }
                }

                // Historical Closed Trades for Active Ticker
                let mut long_entries = Vec::new();
                let mut short_entries = Vec::new();
                let mut win_exits = Vec::new();
                let mut loss_exits = Vec::new();

                for tr in snap
                    .recent_closed_trades
                    .iter()
                    .filter(|tr| tr.ticker.eq_ignore_ascii_case(&snap.config.active_ticker))
                    .take(25)
                {
                    let ex = (tr.opened_at.timestamp() as f64) - t0;
                    let cx = (tr.closed_at.timestamp() as f64) - t0;
                    if cx < -tf_secs * 2.0 {
                        continue;
                    }
                    let ex_clamped = ex.max(0.0);
                    let cx_clamped = cx.max(0.0);
                    let is_long = tr.side.eq_ignore_ascii_case("LONG");
                    let is_win = tr.net_pnl_usd > 0.0;

                    if is_long {
                        long_entries.push([ex_clamped, tr.entry_price]);
                    } else {
                        short_entries.push([ex_clamped, tr.entry_price]);
                    }

                    if is_win {
                        win_exits.push([cx_clamped, tr.exit_price]);
                    } else {
                        loss_exits.push([cx_clamped, tr.exit_price]);
                    }

                    // Dashed connector from Entry -> Exit
                    let conn_col = if is_win { TV_BULL } else { TV_BEAR };
                    plot_ui.line(
                        Line::new(PlotPoints::from(vec![
                            [ex_clamped, tr.entry_price],
                            [cx_clamped, tr.exit_price],
                        ]))
                        .color(Color32::from_rgba_unmultiplied(
                            conn_col.r(),
                            conn_col.g(),
                            conn_col.b(),
                            150,
                        ))
                        .style(LineStyle::dashed_dense())
                        .width(1.3),
                    );

                    plot_ui.text(Text::new(
                        PlotPoint::new(cx_clamped, tr.exit_price),
                        RichText::new(format!(
                            "{} {:+.1}b",
                            if is_win { "WIN" } else { "LOSS" },
                            tr.move_bps
                        ))
                        .small()
                        .strong()
                        .color(conn_col),
                    ));
                }

                if !long_entries.is_empty() {
                    plot_ui.points(
                        Points::new(long_entries)
                            .name("LONG Entry")
                            .shape(MarkerShape::Up)
                            .radius(6.0)
                            .color(TV_BULL),
                    );
                }
                if !short_entries.is_empty() {
                    plot_ui.points(
                        Points::new(short_entries)
                            .name("SHORT Entry")
                            .shape(MarkerShape::Down)
                            .radius(6.0)
                            .color(TV_BEAR),
                    );
                }
                if !win_exits.is_empty() {
                    plot_ui.points(
                        Points::new(win_exits)
                            .name("Win Exit")
                            .shape(MarkerShape::Diamond)
                            .radius(5.5)
                            .color(TV_BULL),
                    );
                }
                if !loss_exits.is_empty() {
                    plot_ui.points(
                        Points::new(loss_exits)
                            .name("Loss Exit")
                            .shape(MarkerShape::Cross)
                            .radius(5.5)
                            .color(TV_BEAR),
                    );
                }

                // Live Bot Setup Signal printed on the current candle
                let setup_dir = snap
                    .last_ai
                    .as_ref()
                    .filter(|d| d.action == "LONG" || d.action == "SHORT")
                    .map(|d| (d.action.as_str(), d.confidence))
                    .or_else(|| {
                        if snap.last_quant.action == "LONG" || snap.last_quant.action == "SHORT" {
                            Some((
                                snap.last_quant.action.as_str(),
                                snap.last_quant.score.abs().clamp(0.0, 1.0),
                            ))
                        } else {
                            None
                        }
                    });

                if let (Some((dir, conf)), Some(last_c)) = (setup_dir, candles.last()) {
                    let is_long = dir == "LONG";
                    let col = if is_long { TV_BULL } else { TV_BEAR };
                    let y_pos = if is_long { last_c.low } else { last_c.high };
                    plot_ui.points(
                        Points::new(vec![[last_c.x_center, y_pos]])
                            .name("⚡ Bot Setup")
                            .shape(MarkerShape::Asterisk)
                            .radius(7.5)
                            .color(TV_AMBER),
                    );
                    plot_ui.text(Text::new(
                        PlotPoint::new(last_c.x_center, y_pos),
                        RichText::new(format!("⚡ {} SETUP ({:.0}%)", dir, conf * 100.0))
                            .small()
                            .strong()
                            .color(col),
                    ));
                }
            }
        });
}
