mod icons;
mod tv_chart;

use crate::config::{Config, DirectionBias, SpeedPreset, StrategyMode, TradingMode};
use crate::engine::{AppSnapshot, Engine, APP_VERSION};
use crate::kalshi;
use crate::ledger::OpenPosition;
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, FontId, RichText, Stroke, Vec2};
use egui_plot::{HLine, Legend, Line, Plot, PlotPoints};
use std::fs;
use std::path::PathBuf;

// Pro-Terminal Dark Palette
const BG_CANVAS: Color32 = Color32::from_rgb(10, 14, 22);
const BG_PANEL: Color32 = Color32::from_rgb(16, 22, 34);
const BG_CARD: Color32 = Color32::from_rgb(22, 30, 46);
const BORDER: Color32 = Color32::from_rgb(38, 50, 72);
const TEXT_PRI: Color32 = Color32::from_rgb(235, 241, 250);
const TEXT_MUTED: Color32 = Color32::from_rgb(142, 158, 182);
const GREEN: Color32 = Color32::from_rgb(34, 197, 94);
const RED: Color32 = Color32::from_rgb(239, 68, 68);
const CYAN: Color32 = Color32::from_rgb(56, 189, 248);
const AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const PURPLE: Color32 = Color32::from_rgb(168, 85, 247);

fn default_chart_frac() -> f32 {
    0.58
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub minimized: bool,
    #[serde(default = "default_chart_frac")]
    pub chart_height_frac: f32,
    #[serde(default)]
    pub right_panel_collapsed: bool,
}

pub fn load_window_state(data_dir: &std::path::Path) -> Option<WindowState> {
    let path = data_dir.join("window_state.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_window_state(data_dir: &std::path::Path, ws: &WindowState) {
    let path = data_dir.join("window_state.json");
    if let Ok(json) = serde_json::to_string_pretty(ws) {
        let _ = fs::write(path, json);
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum ChartTab {
    LivePrice,
    EquityCurve,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum BottomTab {
    ClosedTrades,
    Executions,
    LiveTape,
    BotLog,
}

pub struct ScalperApp {
    engine: Engine,
    rt: tokio::runtime::Handle,
    data_dir: PathBuf,

    // Local UI interaction state
    market_search: String,
    asset_filter: String,
    manual_qty_text: String,
    chart_tab: ChartTab,
    tv_chart: tv_chart::TvChartState,
    bottom_tab: BottomTab,
    chart_height_frac: f32,
    right_panel_collapsed: bool,

    // Window state persistence
    last_window_state: Option<WindowState>,
    last_window_save: std::time::Instant,
    pending_maximize_frames: u8,

    // Embedded TradingView WebView2 (Windows native child viewport)
    #[cfg(target_os = "windows")]
    tv_webview: Option<wry::WebView>,
    #[cfg(target_os = "windows")]
    tv_webview_failed: bool,
    #[cfg(target_os = "windows")]
    last_tv_rect: Option<egui::Rect>,
    #[cfg(target_os = "windows")]
    last_tv_visible: bool,

    // Modals
    show_settings: bool,
    show_pem_editor: bool,
    settings_draft: Config,
    kalshi_test_status: String,
    ollama_test_status: String,
    show_kill_confirm: bool,
    show_live_start_confirm: bool,
    show_reset_paper: bool,
    show_update_modal: bool,
    update_installing: bool,
    reset_paper_amt: String,
    json_patch_input: String,
    json_patch_status: (String, bool),
}

impl ScalperApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        engine: Engine,
        rt: tokio::runtime::Handle,
        data_dir: PathBuf,
    ) -> Self {
        apply_terminal_theme(&cc.egui_ctx);
        let cfg = engine.cfg_store.get();
        let saved_ws = load_window_state(&data_dir);
        let pending_max = if saved_ws.as_ref().map(|w| w.maximized).unwrap_or(false) {
            2
        } else {
            0
        };
        let chart_frac = saved_ws
            .as_ref()
            .map(|w| w.chart_height_frac.clamp(0.25, 0.85))
            .unwrap_or(0.58);
        let right_collapsed = saved_ws
            .as_ref()
            .map(|w| w.right_panel_collapsed)
            .unwrap_or(false);
        Self {
            engine,
            rt,
            data_dir,
            market_search: String::new(),
            asset_filter: String::new(),
            manual_qty_text: "0".into(),
            chart_tab: ChartTab::LivePrice,
            tv_chart: tv_chart::TvChartState::default(),
            bottom_tab: BottomTab::ClosedTrades,
            chart_height_frac: chart_frac,
            right_panel_collapsed: right_collapsed,
            last_window_state: saved_ws,
            last_window_save: std::time::Instant::now(),
            pending_maximize_frames: pending_max,
            #[cfg(target_os = "windows")]
            tv_webview: None,
            #[cfg(target_os = "windows")]
            tv_webview_failed: false,
            #[cfg(target_os = "windows")]
            last_tv_rect: None,
            #[cfg(target_os = "windows")]
            last_tv_visible: false,
            show_settings: false,
            show_pem_editor: false,
            settings_draft: cfg,
            kalshi_test_status: String::new(),
            ollama_test_status: String::new(),
            show_kill_confirm: false,
            show_live_start_confirm: false,
            show_reset_paper: false,
            show_update_modal: false,
            update_installing: false,
            reset_paper_amt: "12.00".into(),
            json_patch_input: String::new(),
            json_patch_status: (String::new(), false),
        }
    }

    #[cfg(target_os = "windows")]
    fn sync_embedded_tv(&mut self, frame: &eframe::Frame, rect: Option<egui::Rect>) {
        let modal_open = self.show_kill_confirm
            || self.show_live_start_confirm
            || self.show_reset_paper
            || self.show_update_modal;

        let target_rect = if modal_open { None } else { rect };

        if let Some(r) = target_rect {
            if r.width() < 50.0 || r.height() < 50.0 {
                return;
            }
            let bounds = wry::Rect {
                position: wry::dpi::LogicalPosition::new(r.min.x as f64, r.min.y as f64).into(),
                size: wry::dpi::LogicalSize::new(r.width() as f64, r.height() as f64).into(),
            };
            if self.tv_webview.is_none() && !self.tv_webview_failed {
                let url = format!("http://127.0.0.1:{}", crate::tv_server::active_port());
                match wry::WebViewBuilder::new()
                    .with_url(&url)
                    .with_bounds(bounds)
                    .with_background_color((19, 23, 34, 255))
                    .build_as_child(frame)
                {
                    Ok(wv) => {
                        self.tv_webview = Some(wv);
                        self.last_tv_rect = Some(r);
                        self.last_tv_visible = true;
                    }
                    Err(_) => {
                        self.tv_webview_failed = true;
                    }
                }
            } else if let Some(ref wv) = self.tv_webview {
                if self.last_tv_rect != Some(r) {
                    let _ = wv.set_bounds(bounds);
                    self.last_tv_rect = Some(r);
                }
                if !self.last_tv_visible {
                    let _ = wv.set_visible(true);
                    self.last_tv_visible = true;
                }
            }
        } else if let Some(ref wv) = self.tv_webview {
            if self.last_tv_visible {
                let _ = wv.set_visible(false);
                self.last_tv_visible = false;
            }
        }
    }

    fn persist_window_state_if_changed(&mut self, ctx: &egui::Context) {
        if self.pending_maximize_frames > 0 {
            self.pending_maximize_frames -= 1;
            if self.pending_maximize_frames == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            return;
        }
        if self.last_window_save.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        let vp = ctx.input(|i| i.viewport().clone());
        let maximized = vp.maximized.unwrap_or(false);
        let minimized = vp.minimized.unwrap_or(false);

        let prev = self.last_window_state.clone();
        // Always record outer_rect.min even when maximized (+16px inset so it stays firmly inside the secondary monitor!)
        let (x, y) = if !minimized {
            if let Some(outer) = vp.outer_rect {
                let inset = if maximized { 16.0 } else { 0.0 };
                (outer.min.x + inset, outer.min.y + inset)
            } else if let Some(ref p) = prev {
                (p.x, p.y)
            } else {
                (100.0, 100.0)
            }
        } else if let Some(ref p) = prev {
            (p.x, p.y)
        } else {
            (100.0, 100.0)
        };

        let (width, height) = if !minimized && !maximized {
            if let Some(inner) = vp.inner_rect {
                (inner.width(), inner.height())
            } else if let Some(ref p) = prev {
                (p.width, p.height)
            } else {
                (1440.0, 880.0)
            }
        } else if let Some(ref p) = prev {
            (p.width, p.height)
        } else {
            (1440.0, 880.0)
        };

        let cur = WindowState {
            x: x.round(),
            y: y.round(),
            width: width.round(),
            height: height.round(),
            maximized,
            minimized,
            chart_height_frac: (self.chart_height_frac * 100.0).round() / 100.0,
            right_panel_collapsed: self.right_panel_collapsed,
        };

        if self.last_window_state.as_ref() != Some(&cur) {
            save_window_state(&self.data_dir, &cur);
            self.last_window_state = Some(cur);
            self.last_window_save = std::time::Instant::now();
        }
    }
}

impl eframe::App for ScalperApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.persist_window_state_if_changed(ctx);

        // Smooth live refresh (100ms when open position/countdown or running, 250ms idle feed)
        let snap = self.engine.snapshot();
        let repaint_ms = if snap.running || !snap.open_positions.is_empty() {
            100
        } else {
            250
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(repaint_ms));

        self.render_top_bar(ctx, &snap);
        self.render_kpi_bar(ctx, &snap);
        self.render_watchlist_bar(ctx, &snap);
        self.render_left_panel(ctx, &snap);
        self.render_right_panel(ctx, &snap);
        let tv_rect = self.render_center_panel(ctx, &snap);

        #[cfg(target_os = "windows")]
        self.sync_embedded_tv(frame, tv_rect);
        #[cfg(not(target_os = "windows"))]
        let _ = (frame, tv_rect);

        if self.show_settings {
            self.render_settings_window(ctx, &snap);
        }
        if self.show_kill_confirm {
            self.render_kill_confirm(ctx);
        }
        if self.show_live_start_confirm {
            self.render_live_start_confirm(ctx, &snap);
        }
        if self.show_reset_paper {
            self.render_reset_paper_modal(ctx);
        }
        if self.show_update_modal {
            self.render_update_modal(ctx, &snap);
        }
    }
}

impl ScalperApp {
    fn render_top_bar(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("K")
                            .strong()
                            .size(16.0)
                            .color(Color32::BLACK)
                            .background_color(CYAN),
                    );
                    ui.label(
                        RichText::new("Kalshi Perps AI Scalper")
                            .strong()
                            .size(15.0)
                            .color(TEXT_PRI),
                    );
                    let has_upd = snap
                        .update_info
                        .as_ref()
                        .map(|u| u.update_available)
                        .unwrap_or(false);
                    let ver_label = if has_upd {
                        format!("⬆ v{} • Update Ready", APP_VERSION)
                    } else {
                        format!("v{}", APP_VERSION)
                    };
                    let ver_btn = egui::Button::new(
                        RichText::new(ver_label)
                            .strong()
                            .size(13.5)
                            .monospace()
                            .color(if has_upd { Color32::BLACK } else { CYAN }),
                    )
                    .fill(if has_upd { GREEN } else { BG_CARD })
                    .stroke(Stroke::new(1.2_f32, if has_upd { GREEN } else { CYAN }))
                    .corner_radius(CornerRadius::same(5))
                    .min_size(Vec2::new(0.0, 26.0));
                    if ui
                        .add(ver_btn)
                        .on_hover_text("Click to check for updates & install from GitHub")
                        .clicked()
                    {
                        self.show_update_modal = true;
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            let _ = eng.check_updates().await;
                        });
                    }

                    let mode_col = match snap.config.mode {
                        TradingMode::Live => RED,
                        TradingMode::Demo => AMBER,
                        TradingMode::Paper => CYAN,
                    };
                    pill(ui, snap.config.mode.as_str(), mode_col, BG_CARD);

                    let status_col = if snap.running { GREEN } else { TEXT_MUTED };
                    pill(
                        ui,
                        if snap.running { "TRADING" } else { "LIVE FEED" },
                        status_col,
                        BG_CARD,
                    );

                    // Active Ticker + Poll Latency
                    let lev_txt = snap
                        .active_market
                        .as_ref()
                        .map(|m| format!("{} ({:.1}x)", m.asset_class, m.leverage_estimate))
                        .unwrap_or_default();
                    pill(
                        ui,
                        &format!("{} {} • {}ms #{}", snap.config.active_ticker, lev_txt, snap.last_poll_ms, snap.tick_seq),
                        TEXT_PRI,
                        BG_CARD,
                    );

                    // Top Auto-Close Countdown Pill (for first open position)
                    if let Some(pos) = snap.open_positions.first() {
                        let max_sec = snap.config.max_hold_seconds as f64;
                        let elapsed = (Utc::now() - pos.opened_at).num_milliseconds().max(0) as f64 / 1000.0;
                        let rem = (max_sec - elapsed).max(0.0);
                        let (txt, col) = if rem <= 0.0 {
                            if snap.running {
                                (format!("⏱ {} CLOSING...", pos.ticker), RED)
                            } else {
                                (format!("⏱ {} PAUSED (TIME UP)", pos.ticker), AMBER)
                            }
                        } else {
                            let c = if rem <= 10.0 { RED } else if rem <= 30.0 { AMBER } else { CYAN };
                            (format!("⏱ {} {}", pos.ticker, fmt_mmss(rem)), c)
                        };
                        pill(ui, &txt, col, Color32::from_rgb(30, 20, 28));
                    }

                    // Right-aligned Action Buttons
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("⚙ Settings").clicked() {
                            self.settings_draft = self.engine.cfg_store.get();
                            self.kalshi_test_status.clear();
                            self.ollama_test_status.clear();
                            self.show_settings = true;
                        }

                        let voice_on = snap.config.voice_enabled;
                        let voice_btn = egui::Button::new(
                            RichText::new(if voice_on { "🔊" } else { "🔇" })
                                .color(if voice_on { CYAN } else { TEXT_MUTED }),
                        );
                        if ui
                            .add(voice_btn)
                            .on_hover_text(if voice_on {
                                "Neural AI Voice Alerts ON — Click to mute"
                            } else {
                                "Neural AI Voice Alerts MUTED — Click to unmute"
                            })
                            .clicked()
                        {
                            let _ = self.engine.cfg_store.update(|c| c.voice_enabled = !c.voice_enabled);
                            self.engine.reload_clients();
                            self.engine.set_toast(
                                if !voice_on {
                                    "Neural AI Voice Alerts enabled"
                                } else {
                                    "Neural AI Voice Alerts muted"
                                },
                                false,
                            );
                        }

                        if let Some(ref upd) = snap.update_info {
                            if upd.update_available {
                                let btn = egui::Button::new(
                                    RichText::new(format!("⬆ Update v{}", upd.latest_version))
                                        .strong()
                                        .color(Color32::BLACK),
                                )
                                .fill(GREEN);
                                if ui.add(btn).clicked() {
                                    let eng = self.engine.clone();
                                    self.rt.spawn(async move {
                                        if let Err(e) = eng.apply_update().await {
                                            eng.set_toast(format!("Update failed: {}", e), true);
                                        }
                                    });
                                }
                            }
                        }

                        let kill_btn = egui::Button::new(
                            RichText::new("⚡ KILL SWITCH").strong().color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(185, 28, 28));
                        if ui.add(kill_btn).clicked() {
                            self.show_kill_confirm = true;
                        }

                        if snap.running {
                            let stop_btn = egui::Button::new(
                                RichText::new("■ Stop Bot").strong().color(Color32::BLACK),
                            )
                            .fill(AMBER);
                            if ui.add(stop_btn).clicked() {
                                self.engine.stop_bot("");
                            }
                        } else {
                            let start_btn = egui::Button::new(
                                RichText::new("▶ Start Bot").strong().color(Color32::BLACK),
                            )
                            .fill(GREEN);
                            if ui.add(start_btn).clicked() {
                                if snap.config.mode == TradingMode::Live {
                                    self.show_live_start_confirm = true;
                                } else if let Err(e) = self.engine.start_bot() {
                                    self.engine.set_toast(e.to_string(), true);
                                }
                            }
                        }
                    });
                });

                // Status / Toast / Error Line
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    let dot_col = if snap.last_poll_error.is_empty() { GREEN } else { RED };
                    ui.label(RichText::new("●").color(dot_col));
                    ui.label(
                        RichText::new(&snap.pipeline_note)
                            .small()
                            .color(TEXT_MUTED),
                    );
                    if !snap.last_poll_error.is_empty() {
                        ui.label(
                            RichText::new(format!("  ⚠ {}", snap.last_poll_error))
                                .small()
                                .color(RED),
                        );
                    }
                    if let Some((ref msg, is_err, ts)) = snap.toast_message {
                        if (Utc::now() - ts).num_seconds() < 6 {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .small()
                                        .strong()
                                        .color(if is_err { RED } else { GREEN }),
                                );
                            });
                        }
                    }
                });
            });
    }

    fn render_kpi_bar(&self, ctx: &egui::Context, snap: &AppSnapshot) {
        egui::TopBottomPanel::top("kpi_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(10, 6)),
            )
            .show(ctx, |ui| {
                let st = &snap.stats;
                ui.columns(8, |cols| {
                    kpi_card(
                        &mut cols[0],
                        "EQUITY / COLLATERAL",
                        &format!("${:.2}", st.equity_usd),
                        TEXT_PRI,
                        &format!("Free: ${:.2} | Start: ${:.2}", st.available_cash_usd, st.starting_bankroll_usd),
                    );
                    let r_col = if st.realized_net_pnl_usd > 0.0 {
                        GREEN
                    } else if st.realized_net_pnl_usd < 0.0 {
                        RED
                    } else {
                        TEXT_PRI
                    };
                    kpi_card(
                        &mut cols[1],
                        "REALIZED NET P&L",
                        &format!("${:+.4}", st.realized_net_pnl_usd),
                        r_col,
                        &format!("ROI: {:+.2}% | Today: ${:+.4}", st.roi_pct, st.daily_net_pnl_usd),
                    );
                    let u_col = if st.unrealized_pnl_usd > 0.0 {
                        GREEN
                    } else if st.unrealized_pnl_usd < 0.0 {
                        RED
                    } else {
                        TEXT_PRI
                    };
                    kpi_card(
                        &mut cols[2],
                        "UNREALIZED P&L",
                        &format!("${:+.4}", st.unrealized_pnl_usd),
                        u_col,
                        &format!("Margin: ${:.2} | Notional: ${:.2}", st.locked_margin_usd, st.open_notional_usd),
                    );
                    kpi_card(
                        &mut cols[3],
                        "WIN / LOSS RECORD",
                        &format!("{}W - {}L", st.wins, st.losses),
                        if st.wins >= st.losses && st.wins > 0 { GREEN } else if st.losses > st.wins { RED } else { TEXT_PRI },
                        &format!("Win Rate: {:.1}% | Streak: {:+}", st.win_rate_pct, st.current_streak),
                    );
                    kpi_card(
                        &mut cols[4],
                        "PROFIT FACTOR / MFE",
                        &format!("{:.2}", st.profit_factor),
                        CYAN,
                        &format!("Avg Peak: +{:.1}b (L: +{:.1}b)", st.avg_peak_bps, st.avg_loser_peak_bps),
                    );
                    kpi_card(
                        &mut cols[5],
                        "AVG WIN ($ / %)",
                        &format!("+${:.4}", st.avg_win_usd),
                        GREEN,
                        &format!("+{:.2}% avg per win", st.avg_win_pct),
                    );
                    kpi_card(
                        &mut cols[6],
                        "AVG LOSS ($ / %)",
                        &format!("-${:.4}", st.avg_loss_usd),
                        RED,
                        &format!("-{:.2}% avg per loss", st.avg_loss_pct),
                    );
                    kpi_card(
                        &mut cols[7],
                        "FEES / MAX DD",
                        &format!("${:.4}", st.total_fees_usd),
                        AMBER,
                        &format!("Max Drawdown: ${:.4}", st.max_drawdown_usd),
                    );
                });
            });
    }

    fn render_watchlist_bar(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        let wl = &snap.config.watchlist;
        if wl.is_empty() {
            return;
        }
        let enabled_count = snap.config.enabled_instruments.len();
        let per_ea = if enabled_count > 0 {
            snap.stats.equity_usd / enabled_count as f64
        } else {
            snap.stats.equity_usd
        };

        egui::TopBottomPanel::top("watchlist_bar")
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("★ WATCHLIST")
                            .small()
                            .strong()
                            .color(AMBER),
                    );
                    ui.label(
                        RichText::new(format!(
                            "({} active • ${:.2}/ea equity split • click ON/OFF to toggle multi-scan)",
                            enabled_count, per_ea
                        ))
                        .small()
                        .color(TEXT_MUTED),
                    );
                });
                ui.add_space(3.0);

                for row in wl.chunks(10) {
                    let cols_n = row.len();
                    ui.columns(cols_n, |cols| {
                        for (idx, tkr) in row.iter().enumerate() {
                            let is_enabled = snap.config.is_instrument_enabled(tkr);
                            let is_active = snap.config.active_ticker.eq_ignore_ascii_case(tkr);
                            let open_pos = snap
                                .open_positions
                                .iter()
                                .find(|p| p.ticker.eq_ignore_ascii_case(tkr));
                            let price_txt = snap
                                .all_markets
                                .iter()
                                .find(|m| m.ticker.eq_ignore_ascii_case(tkr))
                                .map(|m| {
                                    let p = m.bid_f64();
                                    if p > 0.0 { format!("${:.4}", p) } else { "-".into() }
                                })
                                .unwrap_or_else(|| "-".into());

                            let fill = if is_enabled {
                                Color32::from_rgb(12, 48, 30)
                            } else {
                                BG_CARD
                            };
                            let border = if is_enabled {
                                GREEN
                            } else if is_active {
                                CYAN
                            } else {
                                BORDER
                            };

                            egui::Frame::new()
                                .fill(fill)
                                .corner_radius(CornerRadius::same(6))
                                .stroke(Stroke::new(if is_active { 2.0_f32 } else { 1.0_f32 }, border))
                                .inner_margin(egui::Margin::symmetric(6, 4))
                                .show(&mut cols[idx], |ui| {
                                    ui.horizontal(|ui| {
                                        icons::draw_instrument_icon(ui, tkr, 16.0);
                                        let short_tkr = icons::short_symbol(tkr);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(short_tkr)
                                                        .small()
                                                        .strong()
                                                        .color(if is_enabled { GREEN } else { TEXT_PRI }),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text(format!("Click to view {} chart", tkr))
                                            .clicked()
                                        {
                                            let eng = self.engine.clone();
                                            let t = tkr.clone();
                                            self.rt.spawn(async move {
                                                let _ = eng.select_instrument(&t).await;
                                            });
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            let toggle_btn = egui::Button::new(
                                                RichText::new(if is_enabled { "ON" } else { "OFF" })
                                                    .small()
                                                    .strong()
                                                    .color(if is_enabled { Color32::BLACK } else { TEXT_MUTED }),
                                            )
                                            .fill(if is_enabled { GREEN } else { BG_PANEL });
                                            if ui
                                                .add(toggle_btn)
                                                .on_hover_text(if is_enabled {
                                                    "Enabled for multi-instrument scanning — click to disable"
                                                } else {
                                                    "Disabled — click to enable concurrent scanning"
                                                })
                                                .clicked()
                                            {
                                                let t = tkr.clone();
                                                let _ = self.engine.cfg_store.update(|c| c.toggle_instrument_enabled(&t));
                                                self.engine.reload_clients();
                                            }
                                        });
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(price_txt).small().monospace().color(TEXT_MUTED));
                                        if let Some(pos) = open_pos {
                                            let pcol = if pos.unrealized_pnl_usd >= 0.0 { GREEN } else { RED };
                                            ui.label(
                                                RichText::new(format!("{} {:+.1}b", &pos.side[..1], pos.unrealized_bps))
                                                    .small()
                                                    .strong()
                                                    .monospace()
                                                    .color(pcol),
                                            );
                                        }
                                    });
                                });
                        }
                    });
                    ui.add_space(3.0);
                }
            });
    }

    fn render_left_panel(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        egui::SidePanel::left("left_panel_v2")
            .exact_width(275.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::same(8))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                // --- TOP HALF: PERPS INSTRUMENT EXPLORER ---
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Perps Explorer").strong().color(TEXT_PRI));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("↻").on_hover_text("Refresh Kalshi Perps").clicked() {
                            let eng = self.engine.clone();
                            self.rt.spawn(async move {
                                let _ = eng.refresh_markets().await;
                            });
                        }
                        ui.label(
                            RichText::new(format!("{} live", snap.all_markets.len()))
                                .small()
                                .color(TEXT_MUTED),
                        );
                    });
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, cls) in [
                        ("Top", ""),
                        ("★ Starred", "STARRED"),
                        ("Crypto", "Crypto"),
                        ("Equities", "Equities"),
                        ("Indices", "Indices"),
                        ("Metals", "Metals"),
                        ("FX", "FX"),
                        ("Energy", "Energy"),
                    ] {
                        let active = self.asset_filter == cls;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .small()
                                .color(if active { Color32::BLACK } else { TEXT_PRI }),
                        )
                        .fill(if active { CYAN } else { BG_CARD });
                        if ui.add(btn).clicked() {
                            self.asset_filter = cls.to_string();
                        }
                    }
                });

                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.market_search)
                        .hint_text("Filter Perp (BTC, NVDA, GOLD...)")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);

                let q = self.market_search.trim().to_lowercase();
                let list_h = (ui.available_height() * 0.44).max(160.0);
                egui::ScrollArea::vertical()
                    .id_salt("perps_explorer_scroll")
                    .max_height(list_h)
                    .show(ui, |ui| {
                        for m in snap.all_markets.iter().filter(|m| {
                            let class_ok = if self.asset_filter.is_empty() {
                                true
                            } else if self.asset_filter == "STARRED" {
                                snap.config.is_starred(&m.ticker)
                            } else {
                                m.asset_class.eq_ignore_ascii_case(&self.asset_filter)
                            };
                            class_ok
                                && (q.is_empty()
                                    || m.ticker.to_lowercase().contains(&q)
                                    || m.title.to_lowercase().contains(&q)
                                    || m.underlying_ticker.to_lowercase().contains(&q))
                        }).take(80) {
                            let selected = m.ticker.eq_ignore_ascii_case(&snap.config.active_ticker);
                            let starred = snap.config.is_starred(&m.ticker);
                            let enabled = snap.config.is_instrument_enabled(&m.ticker);
                            let frame = egui::Frame::new()
                                .fill(if enabled {
                                    Color32::from_rgb(12, 42, 28)
                                } else if selected {
                                    Color32::from_rgb(24, 44, 68)
                                } else {
                                    BG_CARD
                                })
                                .corner_radius(CornerRadius::same(5))
                                .stroke(Stroke::new(1.0_f32, if enabled { GREEN } else if selected { CYAN } else { BORDER }))
                                .inner_margin(egui::Margin::symmetric(7, 5));
                            frame.show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(if starred { "★" } else { "☆" })
                                                    .size(14.0)
                                                    .color(if starred { AMBER } else { TEXT_MUTED }),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(if starred {
                                            "Remove from Watchlist"
                                        } else {
                                            "Star to add to top Watchlist tiles"
                                        })
                                        .clicked()
                                    {
                                        let t = m.ticker.clone();
                                        let _ = self.engine.cfg_store.update(|c| c.toggle_star(&t));
                                        self.engine.reload_clients();
                                    }
                                    icons::draw_instrument_icon(ui, &m.ticker, 18.0);
                                    let short_name = icons::short_symbol(&m.ticker);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(short_name)
                                                    .strong()
                                                    .size(13.0)
                                                    .color(TEXT_PRI),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(format!("{} — Click to open live chart", m.ticker))
                                        .clicked()
                                    {
                                        let tkr = m.ticker.clone();
                                        let eng = self.engine.clone();
                                        self.rt.spawn(async move {
                                            if let Err(e) = eng.select_instrument(&tkr).await {
                                                eng.set_toast(e.to_string(), true);
                                            }
                                        });
                                    }
                                    icons::draw_leverage_pill(ui, m.leverage_estimate);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("${:.4}", m.bid_f64()))
                                                .small()
                                                .monospace()
                                                .color(GREEN),
                                        );
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} • {:.1}x", m.asset_class, m.leverage_estimate))
                                            .small()
                                            .color(TEXT_MUTED),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let vol_m = m.vol_24h_usd() / 1_000_000.0;
                                        ui.label(
                                            RichText::new(format!("24h ${:.1}M", vol_m))
                                                .small()
                                                .monospace()
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });
                            });
                            ui.add_space(3.0);
                        }
                    });

                ui.separator();

                // --- BOTTOM HALF: LIVE POSITIONS & AUTO-CLOSE COUNTDOWN ---
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Live Positions & Timer").strong().color(TEXT_PRI));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let cnt = snap.open_positions.len();
                        let badge_txt = if cnt == 0 {
                            "FLAT".to_string()
                        } else {
                            format!("{} OPEN", cnt)
                        };
                        pill(
                            ui,
                            &badge_txt,
                            if cnt == 0 { TEXT_MUTED } else { GREEN },
                            BG_CARD,
                        );
                    });
                });

                // 1-Click Hold Max Timer Pills
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Hold Max:").small().color(TEXT_MUTED));
                    for (lbl, secs) in [("15s", 15u64), ("30s", 30), ("60s", 60), ("3m", 180)] {
                        let active = snap.config.max_hold_seconds == secs;
                        let btn = egui::Button::new(
                            RichText::new(lbl)
                                .small()
                                .color(if active { Color32::BLACK } else { TEXT_PRI }),
                        )
                        .fill(if active { CYAN } else { BG_CARD });
                        if ui.add(btn).clicked() {
                            self.engine.set_hold_seconds(secs);
                        }
                    }
                });
                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .id_salt("positions_scroll")
                    .max_height((ui.available_height() - 62.0).max(110.0))
                    .show(ui, |ui| {
                        if snap.open_positions.is_empty() {
                            ui.label(RichText::new("No open Perps position.").small().color(TEXT_MUTED));
                        } else {
                            for pos in &snap.open_positions {
                                self.render_position_card(ui, snap, pos);
                                ui.add_space(5.0);
                            }
                        }
                    });

                ui.separator();
                // Manual Trade Quick Controls
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Qty:").small().color(TEXT_MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.manual_qty_text)
                            .desired_width(48.0)
                            .hint_text("0=auto"),
                    );
                    let qty = self.manual_qty_text.trim().parse::<f64>().unwrap_or(0.0);
                    if ui
                        .add(egui::Button::new(RichText::new("Long").strong().color(Color32::BLACK)).fill(GREEN))
                        .clicked()
                    {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            if let Err(e) = eng.manual_trade("LONG", qty).await {
                                eng.set_toast(e.to_string(), true);
                            }
                        });
                    }
                    if ui
                        .add(egui::Button::new(RichText::new("Short").strong().color(Color32::WHITE)).fill(RED))
                        .clicked()
                    {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            if let Err(e) = eng.manual_trade("SHORT", qty).await {
                                eng.set_toast(e.to_string(), true);
                            }
                        });
                    }
                    if ui.button("Close").clicked() {
                        let eng = self.engine.clone();
                        let tkr = snap
                            .open_positions
                            .first()
                            .map(|p| p.ticker.clone())
                            .unwrap_or_else(|| snap.config.active_ticker.clone());
                        self.rt.spawn(async move {
                            if let Err(e) = eng.manual_close_position(&tkr, "Manual close").await {
                                eng.set_toast(e.to_string(), true);
                            }
                        });
                    }
                });
            });
    }

    fn render_position_card(&mut self, ui: &mut egui::Ui, snap: &AppSnapshot, pos: &OpenPosition) {
        let side_col = if pos.side == "LONG" { GREEN } else { RED };
        let pnl_col = if pos.unrealized_pnl_usd >= 0.0 { GREEN } else { RED };
        let max_sec = snap.config.max_hold_seconds.max(5) as f64;
        let elapsed = (Utc::now() - pos.opened_at).num_milliseconds().max(0) as f64 / 1000.0;
        let rem = (max_sec - elapsed).max(0.0);
        let frac = (rem / max_sec).clamp(0.0, 1.0) as f32;
        let is_selected = pos.ticker.eq_ignore_ascii_case(&snap.config.active_ticker);

        let sl_bps = snap.config.stop_loss_bps.max(1.0);
        let tp_bps = snap.config.take_profit_bps.max(1.0);
        let is_long = pos.side.eq_ignore_ascii_case("LONG");
        let sl_price = if is_long {
            pos.entry_price * (1.0 - sl_bps / 10_000.0)
        } else {
            pos.entry_price * (1.0 + sl_bps / 10_000.0)
        };
        let tp_price = if is_long {
            pos.entry_price * (1.0 + tp_bps / 10_000.0)
        } else {
            pos.entry_price * (1.0 - tp_bps / 10_000.0)
        };
        let slider_frac = ((pos.unrealized_bps + sl_bps) / (sl_bps + tp_bps)).clamp(0.0, 1.0) as f32;

        let mut select_clicked = false;
        let mut close_clicked = false;

        let frame_resp = egui::Frame::new()
            .fill(if is_selected { Color32::from_rgb(24, 38, 58) } else { BG_CARD })
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(if is_selected { 1.8_f32 } else { 1.0_f32 }, if is_selected { CYAN } else { side_col }))
            .inner_margin(egui::Margin::same(7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    icons::draw_instrument_icon(ui, &pos.ticker, 16.0);
                    let short_tkr = icons::short_symbol(&pos.ticker);
                    ui.label(
                        RichText::new(format!("{} {} {:.2}", short_tkr, pos.side, pos.qty))
                            .strong()
                            .monospace()
                            .color(side_col),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Close").clicked() {
                            close_clicked = true;
                            let eng = self.engine.clone();
                            let tkr = pos.ticker.clone();
                            self.rt.spawn(async move {
                                if let Err(e) = eng.manual_close_position(&tkr, "Manual card close").await {
                                    eng.set_toast(e.to_string(), true);
                                }
                            });
                        }
                    });
                });

                // --- OPEN POSITION MINI GRADIENT SLIDER (SL -> Entry -> TP) ---
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Open Position").small().color(TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("${:+.4} ({:+.1}b)", pos.unrealized_pnl_usd, pos.unrealized_bps))
                                .small()
                                .strong()
                                .monospace()
                                .color(pnl_col),
                        );
                    });
                });

                let bar_w = ui.available_width().max(80.0);
                let (slider_rect, _slider_resp) =
                    ui.allocate_exact_size(Vec2::new(bar_w, 16.0), egui::Sense::hover());
                let painter = ui.painter();
                let track_h = 5.0;
                let cy = slider_rect.center().y;
                let track_rect = egui::Rect::from_min_max(
                    egui::pos2(slider_rect.min.x, cy - track_h * 0.5),
                    egui::pos2(slider_rect.max.x, cy + track_h * 0.5),
                );

                // Smooth red -> dark neutral -> green horizontal gradient bar
                let segs = 24;
                let seg_w = track_rect.width() / segs as f32;
                for i in 0..segs {
                    let t = (i as f32 + 0.5) / segs as f32;
                    let col = if t < 0.5 {
                        let k = t * 2.0;
                        Color32::from_rgb(
                            (239.0 * (1.0 - k) + 58.0 * k) as u8,
                            (68.0 * (1.0 - k) + 46.0 * k) as u8,
                            (68.0 * (1.0 - k) + 48.0 * k) as u8,
                        )
                    } else {
                        let k = (t - 0.5) * 2.0;
                        Color32::from_rgb(
                            (58.0 * (1.0 - k) + 34.0 * k) as u8,
                            (46.0 * (1.0 - k) + 197.0 * k) as u8,
                            (48.0 * (1.0 - k) + 94.0 * k) as u8,
                        )
                    };
                    let r = egui::Rect::from_min_max(
                        egui::pos2(track_rect.min.x + i as f32 * seg_w, track_rect.min.y),
                        egui::pos2(track_rect.min.x + (i + 1) as f32 * seg_w + 0.5, track_rect.max.y),
                    );
                    painter.rect_filled(r, CornerRadius::same(2), col);
                }

                // Crisp vertical white needle indicator at current position
                let needle_x = track_rect.min.x + track_rect.width() * slider_frac;
                painter.rect_filled(
                    egui::Rect::from_center_size(egui::pos2(needle_x, cy), Vec2::new(2.5, 13.0)),
                    CornerRadius::same(1),
                    Color32::WHITE,
                );

                // Bottom labels: Max Loss | Entry | Target
                ui.columns(3, |cols| {
                    cols[0].vertical(|ui| {
                        ui.label(RichText::new("Max Loss").size(10.0).strong().color(RED));
                        ui.label(RichText::new(format!("${:.4}", sl_price)).size(10.0).monospace().color(TEXT_MUTED));
                    });
                    cols[1].vertical_centered(|ui| {
                        ui.label(RichText::new("Entry").size(10.0).color(TEXT_MUTED));
                        ui.label(RichText::new(format!("${:.4}", pos.entry_price)).size(10.0).monospace().color(TEXT_PRI));
                    });
                    cols[2].with_layout(egui::Layout::top_down(egui::Align::RIGHT), |ui| {
                        ui.label(RichText::new("Target").size(10.0).strong().color(GREEN));
                        ui.label(RichText::new(format!("${:.4}", tp_price)).size(10.0).monospace().color(TEXT_MUTED));
                    });
                });

                ui.add_space(3.0);
                // Live Countdown Progress Bar
                let timer_txt = if rem <= 0.0 {
                    if snap.running { "CLOSING NOW".into() } else { "TIME UP (PAUSED)".into() }
                } else {
                    format!("{} left", fmt_mmss(rem))
                };
                let bar_col = if rem <= 10.0 { RED } else if rem <= 30.0 { AMBER } else { CYAN };
                ui.add(
                    egui::ProgressBar::new(frac)
                        .fill(bar_col)
                        .text(RichText::new(format!("⏱ {} ({:.0}s/{:.0}s)", timer_txt, elapsed, max_sec)).small().monospace()),
                );

                ui.label(
                    RichText::new(format!(
                        "Peak {:+.1}b • Margin ${:.2} ({:.1}x)",
                        pos.best_favorable_bps, pos.margin_used_usd, pos.leverage
                    ))
                    .small()
                    .monospace()
                    .color(TEXT_MUTED),
                );
                if let Some(tp) = snap.tp_orders.iter().find(|t| t.ticker.eq_ignore_ascii_case(&pos.ticker)) {
                    ui.label(
                        RichText::new(format!(
                            "📌 Resting Maker TP: ${:.4}",
                            tp.price
                        ))
                        .small()
                        .monospace()
                        .color(GREEN),
                    );
                }
            });

        if !close_clicked
            && ui.rect_contains_pointer(frame_resp.response.rect)
            && ui.input(|i| i.pointer.primary_clicked())
        {
            select_clicked = true;
        }

        if select_clicked {
            self.chart_tab = ChartTab::LivePrice;
            let eng = self.engine.clone();
            let tkr = pos.ticker.clone();
            self.rt.spawn(async move {
                let _ = eng.select_instrument(&tkr).await;
            });
        }
    }

    fn render_right_panel(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        if self.right_panel_collapsed {
            egui::SidePanel::right("right_panel_collapsed_strip")
                .exact_width(24.0)
                .frame(
                    egui::Frame::new()
                        .fill(BG_PANEL)
                        .inner_margin(egui::Margin::symmetric(2, 8))
                        .stroke(Stroke::new(1.0_f32, BORDER)),
                )
                .show(ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        if ui
                            .small_button("◀")
                            .on_hover_text("Expand Orderbook & AI Brain panel")
                            .clicked()
                        {
                            self.right_panel_collapsed = false;
                        }
                    });
                });
            return;
        }

        egui::SidePanel::right("right_panel")
            .default_width(305.0)
            .min_width(265.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::same(8))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                // --- ORDERBOOK LADDER ---
                ui.horizontal(|ui| {
                    if ui
                        .small_button("▶")
                        .on_hover_text("Collapse right panel for more chart width")
                        .clicked()
                    {
                        self.right_panel_collapsed = true;
                    }
                    ui.label(RichText::new("Perps Orderbook").strong().color(TEXT_PRI));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let sp = snap.active_book.as_ref().map(|b| b.spread_bps).unwrap_or(0.0);
                        ui.label(
                            RichText::new(format!("Spread: {:.1} bps", sp))
                                .small()
                                .monospace()
                                .color(CYAN),
                        );
                    });
                });
                ui.add_space(3.0);

                if let Some(ref ob) = snap.active_book {
                    let asks: Vec<_> = ob.asks.iter().take(6).rev().collect();
                    let bids: Vec<_> = ob.bids.iter().take(6).collect();
                    let max_q = asks
                        .iter()
                        .chain(bids.iter())
                        .map(|l| l.qty)
                        .fold(1.0f64, f64::max);

                    for a in asks {
                        ob_row(ui, a.price, a.qty, max_q, RED);
                    }
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .inner_margin(egui::Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "MID ${:.4}  ({:.4} / {:.4})",
                                        ob.mid_price, ob.best_bid, ob.best_ask
                                    ))
                                    .small()
                                    .strong()
                                    .monospace()
                                    .color(CYAN),
                                );
                            });
                        });
                    for b in bids {
                        ob_row(ui, b.price, b.qty, max_q, GREEN);
                    }
                } else {
                    ui.label(RichText::new("Loading live Perps book...").small().color(TEXT_MUTED));
                }

                ui.add_space(6.0);
                ui.separator();

                // --- LOCAL OLLAMA AI BRAIN ---
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Local Ollama AI Brain").strong().color(TEXT_PRI));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (lbl, col) = if snap.ai_thinking {
                            ("THINKING...", PURPLE)
                        } else if snap.ollama_timed_out {
                            ("SLOW / TIMEOUT", AMBER)
                        } else if snap.ollama_connected {
                            ("CONNECTED", GREEN)
                        } else {
                            ("OFFLINE", AMBER)
                        };
                        pill(ui, lbl, col, BG_CARD);
                    });
                });

                // 1-Click Strategy Presets
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Preset:").small().color(TEXT_MUTED));
                    if ui.small_button("🎯 Maker 4bps").on_hover_text("Recommended: 2bps Maker entry + 2bps Maker TP = 4bps total fee! TP +35 / SL -28 bps, 5m hold").clicked() {
                        self.engine.apply_speed_preset(SpeedPreset::Fast);
                    }
                    if ui.small_button("⚡ Turbo").on_hover_text("Instant Taker entry + 2bps Maker TP = 14bps RT on wins, TP +45 / SL -30 bps, 4m hold").clicked() {
                        self.engine.apply_speed_preset(SpeedPreset::Turbo);
                    }
                    if ui.small_button("⚖ Swing 4bps").on_hover_text("Maker-both-ways (4bps RT fee), TP +65 / SL -38 bps, 10m hold").clicked() {
                        self.engine.apply_speed_preset(SpeedPreset::Balanced);
                    }
                });

                // 1-Click Direction Bias / Macro Trend Filter
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bias:").small().color(TEXT_MUTED));
                    for (lbl, bias, active_col) in [
                        ("Auto", DirectionBias::AutoTrend, CYAN),
                        ("Both", DirectionBias::Both, PURPLE),
                        ("Long", DirectionBias::LongOnly, GREEN),
                        ("Short", DirectionBias::ShortOnly, RED),
                    ] {
                        let active = snap.config.direction_bias == bias;
                        let btn = egui::Button::new(
                            RichText::new(lbl)
                                .small()
                                .strong()
                                .color(if active { Color32::BLACK } else { TEXT_PRI }),
                        )
                        .fill(if active { active_col } else { BG_CARD });
                        if ui
                            .add(btn)
                            .on_hover_text(match bias {
                                DirectionBias::AutoTrend => "Auto-Trend: blocks LONG in Macro BEAR trend, blocks SHORT in Macro BULL trend",
                                DirectionBias::Both => "Allow both LONG and SHORT entries",
                                DirectionBias::LongOnly => "Only allow LONG entries (blocks all SHORTs)",
                                DirectionBias::ShortOnly => "Only allow SHORT entries (blocks all LONGs)",
                            })
                            .clicked()
                        {
                            let _ = self.engine.cfg_store.update(|c| c.direction_bias = bias);
                            self.engine.publish_snapshot();
                            self.engine.set_toast(format!("Direction Bias set to {}", bias.short_label()), false);
                        }
                    }
                });

                ui.add_space(4.0);
                // Model Dropdown (sorted smallest/fastest first, showing size in GB)
                let mut cur_model = snap.config.ollama_model.clone();
                let mut sorted_models = snap.ollama_models.clone();
                sorted_models.sort_by_key(|m| if m.size == 0 { u64::MAX } else { m.size });
                egui::ComboBox::from_id_salt("quick_ollama_model")
                    .selected_text(&cur_model)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for m in &sorted_models {
                            let gb = m.size as f64 / 1_073_741_824.0;
                            let size_tag = if gb >= 0.1 {
                                format!(" ({:.1} GB)", gb)
                            } else {
                                String::new()
                            };
                            let tag = if crate::ollama::is_slow_vision_model(&m.name) {
                                format!("{}{} [vision]", m.name, size_tag)
                            } else {
                                format!("{}{}", m.name, size_tag)
                            };
                            if ui.selectable_value(&mut cur_model, m.name.clone(), tag).changed() {
                                let _ = self.engine.cfg_store.update(|c| c.ollama_model = cur_model.clone());
                                self.engine.reload_clients();
                            }
                        }
                    });

                // Strategy Mode Dropdown
                let mut cur_strat = snap.config.strategy_mode;
                egui::ComboBox::from_id_salt("quick_strategy_mode")
                    .selected_text(cur_strat.label())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for sm in [
                            StrategyMode::HybridAI,
                            StrategyMode::QuantOnly,
                            StrategyMode::AIAutonomous,
                        ] {
                            if ui.selectable_value(&mut cur_strat, sm, sm.label()).changed() {
                                let _ = self.engine.cfg_store.update(|c| c.strategy_mode = cur_strat);
                                self.engine.reload_clients();
                            }
                        }
                    });

                ui.add_space(4.0);
                let has_fast_model = snap
                    .ollama_models
                    .iter()
                    .any(|m| m.size > 0 && m.size <= 3_500_000_000 && !crate::ollama::is_slow_vision_model(&m.name));
                ui.horizontal_wrapped(|ui| {
                    let ask_btn = egui::Button::new(
                        RichText::new("⚡ Ask Ollama Now").strong().color(Color32::BLACK),
                    )
                    .fill(GREEN);
                    if ui.add(ask_btn).clicked() {
                        if let Err(e) = self.engine.trigger_ai_analysis_now(&self.rt) {
                            self.engine.set_toast(e.to_string(), true);
                        }
                    }
                    if ui.button("↻").on_hover_text("Refresh Ollama Models").clicked() {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            let _ = eng.check_ollama().await;
                        });
                    }
                    let tune_on = snap.config.ai_auto_tune_enabled;
                    let tune_toggle = egui::Button::new(
                        RichText::new(if tune_on { "🧠 Auto-Tune: ON" } else { "🧠 Auto-Tune: OFF" })
                            .small()
                            .strong()
                            .color(if tune_on { Color32::BLACK } else { TEXT_MUTED }),
                    )
                    .fill(if tune_on { PURPLE } else { BG_CARD });
                    if ui
                        .add(tune_toggle)
                        .on_hover_text("Automatically asks local Ollama every 5 closed trades to optimize your JSON settings for higher win rate")
                        .clicked()
                    {
                        let _ = self.engine.cfg_store.update(|c| c.ai_auto_tune_enabled = !c.ai_auto_tune_enabled);
                        self.engine.reload_clients();
                    }
                    if ui
                        .small_button("⚡ Tune Now")
                        .on_hover_text("Ask local Ollama right now to analyze your recent trades and optimize your JSON settings")
                        .clicked()
                    {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            match eng.run_ai_auto_tune().await {
                                Ok(_) => {}
                                Err(e) => eng.set_toast(format!("Auto-Tune: {}", e), true),
                            }
                        });
                    }
                    if !snap.last_auto_tune_note.is_empty() {
                        ui.label(
                            RichText::new(&snap.last_auto_tune_note)
                                .small()
                                .color(PURPLE),
                        );
                    }
                    if !has_fast_model && snap.ollama_connected {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("⬇ Pull qwen2.5:3b").small().color(Color32::BLACK))
                                    .fill(CYAN),
                            )
                            .on_hover_text("Download lightweight 1.9 GB qwen2.5:3b (~250ms per decision) directly into Ollama")
                            .clicked()
                        {
                            let eng = self.engine.clone();
                            self.rt.spawn(async move {
                                if let Err(e) = eng.pull_ollama_model("qwen2.5:3b").await {
                                    eng.set_toast(format!("Pull failed: {}", e), true);
                                }
                            });
                        }
                    }
                });

                if !snap.last_ollama_error.is_empty() && snap.config.strategy_mode != StrategyMode::QuantOnly {
                    ui.add_space(3.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(55, 22, 26))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("⚠ {}", snap.last_ollama_error))
                                    .small()
                                    .color(Color32::from_rgb(254, 202, 202)),
                            );
                            ui.add_space(3.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui.small_button("⚡ Quant Only (0ms)").clicked() {
                                    let _ = self.engine.cfg_store.update(|c| c.strategy_mode = StrategyMode::QuantOnly);
                                    self.engine.reload_clients();
                                    self.engine.set_toast("Switched to Quant Only (0ms AI)!", false);
                                }
                                if ui.small_button("⬇ Install qwen2.5:3b").clicked() {
                                    let eng = self.engine.clone();
                                    self.rt.spawn(async move {
                                        if let Err(e) = eng.pull_ollama_model("qwen2.5:3b").await {
                                            eng.set_toast(format!("Pull failed: {}", e), true);
                                        }
                                    });
                                }
                            });
                        });
                }

                ui.add_space(5.0);
                if let Some(ref d) = snap.last_ai {
                    let ac = match d.action.as_str() {
                        "LONG" => GREEN,
                        "SHORT" => RED,
                        "EXIT" => AMBER,
                        _ => TEXT_MUTED,
                    };
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .corner_radius(CornerRadius::same(5))
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{} ({:.0}%)", d.action, d.confidence * 100.0))
                                        .strong()
                                        .monospace()
                                        .color(ac),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("{} • {}ms", d.entry_style, d.latency_ms))
                                            .small()
                                            .monospace()
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                            ui.label(RichText::new(&d.reasoning).small().color(TEXT_PRI));
                        });
                }

                ui.add_space(4.0);
                ui.label(RichText::new("Recent AI Decisions").small().color(TEXT_MUTED));
                egui::ScrollArea::vertical()
                    .id_salt("ai_hist_scroll")
                    .show(ui, |ui| {
                        for d in snap.ai_history.iter().skip(1).take(12) {
                            ui.label(
                                RichText::new(format!(
                                    "[{}] {} ({:.0}%) — {}",
                                    d.timestamp.format("%H:%M:%S"),
                                    d.action,
                                    d.confidence * 100.0,
                                    d.reasoning
                                ))
                                .small()
                                .color(TEXT_MUTED),
                            );
                        }
                    });
            });
    }

    fn render_center_panel(&mut self, ctx: &egui::Context, snap: &AppSnapshot) -> Option<egui::Rect> {
        let mut tv_rect: Option<egui::Rect> = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_CANVAS).inner_margin(egui::Margin::same(8)))
            .show(ctx, |ui| {
                // --- HIGH-VISIBILITY LIVE TRADE PROFIT / LOSS BANNER ---
                let active_pos = snap
                    .open_positions
                    .iter()
                    .find(|p| p.ticker.eq_ignore_ascii_case(&snap.config.active_ticker))
                    .or_else(|| snap.open_positions.first());

                if let Some(pos) = active_pos {
                    let exit_fee_bps = if snap.config.prefer_maker_orders {
                        snap.config.default_maker_fee_bps
                    } else {
                        snap.config.default_taker_fee_bps
                    };
                    let est_exit_fee = pos.notional_usd * (exit_fee_bps / 10_000.0);
                    let net_after_fees = pos.unrealized_pnl_usd - pos.entry_fee_usd - est_exit_fee;
                    let in_profit = net_after_fees > 0.0;
                    let accent = if in_profit { GREEN } else { RED };
                    let bg = if in_profit {
                        Color32::from_rgb(10, 48, 30)
                    } else {
                        Color32::from_rgb(56, 15, 22)
                    };
                    let move_bps = pos.unrealized_bps;
                    let held = (Utc::now() - pos.opened_at).num_seconds().max(0) as f64;
                    let rem = (snap.config.max_hold_seconds as f64 - held).max(0.0);

                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(CornerRadius::same(8))
                        .stroke(Stroke::new(2.0_f32, accent))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if in_profit { "▲ IN PROFIT" } else { "▼ IN LOSS" })
                                        .strong()
                                        .size(16.0)
                                        .color(accent),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!("{} {:.2} {}", pos.side, pos.qty, pos.ticker))
                                        .strong()
                                        .size(14.0)
                                        .color(TEXT_PRI),
                                );
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "Net ${:+.4}  ({:+.1} bps)",
                                        net_after_fees, move_bps
                                    ))
                                    .strong()
                                    .monospace()
                                    .size(17.0)
                                    .color(accent),
                                );

                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let close_btn = egui::Button::new(
                                        RichText::new("Close Now").strong().color(Color32::BLACK),
                                    )
                                    .fill(accent);
                                    if ui.add(close_btn).clicked() {
                                        let eng = self.engine.clone();
                                        let tkr = pos.ticker.clone();
                                        self.rt.spawn(async move {
                                            if let Err(e) = eng
                                                .manual_close_position(&tkr, "Manual close from live P&L banner")
                                                .await
                                            {
                                                eng.set_toast(format!("Close error: {}", e), true);
                                            }
                                        });
                                    }
                                    let (timer_txt, timer_col) = if snap.config.max_hold_seconds == 0 {
                                        (format!("⏱ {} (∞)", fmt_mmss(held)), TEXT_PRI)
                                    } else if held >= snap.config.max_hold_seconds as f64 {
                                        let ot_cap = (snap.config.max_hold_seconds as f64) * 1.5;
                                        let ot_rem = (ot_cap - held).max(0.0);
                                        (format!("⏱ OT {}", fmt_mmss(ot_rem)), AMBER)
                                    } else {
                                        (
                                            format!("⏱ {}", fmt_mmss(rem)),
                                            if rem <= 15.0 { RED } else { TEXT_PRI },
                                        )
                                    };
                                    ui.label(
                                        RichText::new(timer_txt)
                                            .strong()
                                            .monospace()
                                            .size(13.0)
                                            .color(timer_col),
                                    );
                                });
                            });

                            // Visual SL -> Entry -> TP progress bar
                            let sl = snap.config.stop_loss_bps.max(1.0);
                            let tp = snap.config.take_profit_bps.max(1.0);
                            let frac = ((move_bps + sl) / (sl + tp)).clamp(0.0, 1.0) as f32;
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("SL -{:.0} bps", sl)).small().monospace().color(RED));
                                let bar_w = (ui.available_width() - 85.0).max(60.0);
                                ui.add(
                                    egui::ProgressBar::new(frac)
                                        .desired_width(bar_w)
                                        .desired_height(8.0)
                                        .fill(accent),
                                );
                                ui.label(RichText::new(format!("TP +{:.0} bps", tp)).small().monospace().color(GREEN));
                            });
                        });
                    ui.add_space(6.0);
                }

                // --- CHART HEADER ---
                ui.horizontal(|ui| {
                    icons::draw_instrument_icon(ui, &snap.config.active_ticker, 22.0);
                    let short_name = icons::short_symbol(&snap.config.active_ticker);
                    ui.label(RichText::new(short_name).strong().size(16.0).color(TEXT_PRI));
                    if let Some(m) = snap.active_market.as_ref() {
                        icons::draw_leverage_pill(ui, m.leverage_estimate);
                        ui.label(
                            RichText::new(format!("{} ({})", m.title, m.asset_class))
                                .small()
                                .color(TEXT_MUTED),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let tv_btn = egui::Button::new(
                            RichText::new("📺 Live TradingView (Bot Setups)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(41, 98, 255));
                        if ui
                            .add(tv_btn)
                            .on_hover_text("Opens a real TradingView Lightweight Charts window synced live with your bot's candles, setups, TP/SL zones, and trades")
                            .clicked()
                        {
                            crate::tv_server::open_tv_window();
                        }
                        if ui
                            .selectable_label(self.chart_tab == ChartTab::EquityCurve, "Equity Curve")
                            .clicked()
                        {
                            self.chart_tab = ChartTab::EquityCurve;
                        }
                        if ui
                            .selectable_label(self.chart_tab == ChartTab::LivePrice, "🕯 Live Chart")
                            .clicked()
                        {
                            self.chart_tab = ChartTab::LivePrice;
                        }
                    });
                });

                // --- 60 FPS NATIVE GPU TRADINGVIEW CHART ---
                let avail_total_h = ui.available_height().max(320.0);
                let chart_h = (avail_total_h * self.chart_height_frac)
                    .clamp(180.0, (avail_total_h - 115.0).max(180.0));
                let chart_stroke = match active_pos {
                    Some(p) => {
                        let exit_fee_bps = if snap.config.prefer_maker_orders {
                            snap.config.default_maker_fee_bps
                        } else {
                            snap.config.default_taker_fee_bps
                        };
                        let net = p.unrealized_pnl_usd - p.entry_fee_usd - p.notional_usd * (exit_fee_bps / 10_000.0);
                        if net > 0.0 {
                            Stroke::new(2.0_f32, GREEN)
                        } else {
                            Stroke::new(2.0_f32, RED)
                        }
                    }
                    None => Stroke::new(1.0_f32, BORDER),
                };
                egui::Frame::new()
                    .fill(Color32::from_rgb(19, 23, 34)) // TradingView dark canvas
                    .corner_radius(CornerRadius::same(6))
                    .stroke(chart_stroke)
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        match self.chart_tab {
                            ChartTab::LivePrice => {
                                #[cfg(target_os = "windows")]
                                {
                                    if !self.tv_webview_failed {
                                        let avail_w = ui.available_width().max(200.0);
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::new(avail_w, chart_h),
                                            egui::Sense::hover(),
                                        );
                                        tv_rect = Some(rect);
                                    } else {
                                        tv_chart::render_tv_chart(ui, snap, &mut self.tv_chart, chart_h);
                                    }
                                }
                                #[cfg(not(target_os = "windows"))]
                                {
                                    tv_chart::render_tv_chart(ui, snap, &mut self.tv_chart, chart_h);
                                }
                            }
                            ChartTab::EquityCurve => {
                                let pts: PlotPoints = snap
                                    .stats
                                    .equity_curve
                                    .iter()
                                    .enumerate()
                                    .map(|(i, p)| [i as f64, p.equity_usd])
                                    .collect();
                                Plot::new("native_equity_plot")
                                    .height(chart_h)
                                    .legend(Legend::default())
                                    .x_axis_label("Trade #")
                                    .y_axis_label("Equity ($)")
                                    .show(ui, |plot_ui| {
                                        plot_ui.line(Line::new(pts).name("Equity ($)").color(GREEN).width(2.2_f32));
                                        plot_ui.hline(
                                            HLine::new(snap.stats.starting_bankroll_usd)
                                                .name("Starting Bankroll")
                                                .color(TEXT_MUTED)
                                                .style(egui_plot::LineStyle::dashed_dense()),
                                        );
                                    });
                            }
                        }
                    });

                // --- DRAGGABLE HORIZONTAL SPLITTER BAR (drag up/down for more chart space) ---
                let split_w = ui.available_width().max(100.0);
                let (split_rect, split_resp) = ui.allocate_exact_size(
                    Vec2::new(split_w, 8.0),
                    egui::Sense::click_and_drag(),
                );
                let split_col = if split_resp.dragged() || split_resp.hovered() {
                    CYAN
                } else {
                    BORDER
                };
                if split_resp.hovered() || split_resp.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if split_resp.dragged() {
                    let dy = split_resp.drag_delta().y;
                    self.chart_height_frac =
                        (self.chart_height_frac + dy / avail_total_h).clamp(0.25, 0.85);
                }
                let p = ui.painter();
                let cy = split_rect.center().y;
                p.line_segment(
                    [egui::pos2(split_rect.min.x, cy), egui::pos2(split_rect.max.x, cy)],
                    Stroke::new(1.0_f32, split_col),
                );
                p.rect_filled(
                    egui::Rect::from_center_size(split_rect.center(), Vec2::new(44.0, 3.0)),
                    CornerRadius::same(2),
                    split_col,
                );
                // --- QUANT MICROSTRUCTURE STRIP ---
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .corner_radius(CornerRadius::same(5))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        let s = &snap.last_snap;
                        let q = &snap.last_quant;
                        ui.horizontal_wrapped(|ui| {
                            let tr_lbl = if s.macro_trend.is_empty() { "FLAT" } else { &s.macro_trend };
                            let tr_col = if tr_lbl == "BULL" { GREEN } else if tr_lbl == "BEAR" { RED } else { TEXT_MUTED };
                            metric_inline(ui, "TREND", &format!("{} ({:+.1}bps)", tr_lbl, s.macro_trend_bps), tr_col);
                            let choppy = crate::strategy::is_choppy_regime(s);
                            metric_inline(
                                ui,
                                "REGIME",
                                if choppy { "CHOP (AUTO-FADE)" } else { "TREND (MOMENTUM)" },
                                if choppy { AMBER } else { CYAN },
                            );
                            metric_inline(ui, "REF", &format!("{:+.1}bps", s.ref_momentum_bps), if s.ref_momentum_bps > 0.5 { GREEN } else if s.ref_momentum_bps < -0.5 { RED } else { TEXT_PRI });
                            metric_inline(ui, "BASIS", &format!("{:+.1}bps", s.basis_bps), CYAN);
                            metric_inline(ui, "OBI", &format!("{:+.2}", s.obi), if s.obi > 0.15 { GREEN } else if s.obi < -0.15 { RED } else { TEXT_PRI });
                            metric_inline(ui, "TAPE", &format!("{:+.2}", s.tape_delta), if s.tape_delta > 0.15 { GREEN } else if s.tape_delta < -0.15 { RED } else { TEXT_PRI });
                            metric_inline(ui, "RSI", &format!("{:.0}", s.rsi14), if s.rsi14 > 70.0 { RED } else if s.rsi14 < 30.0 { GREEN } else { TEXT_PRI });
                            metric_inline(ui, "VOL", &format!("{:.1}bps", s.volatility_bps), TEXT_MUTED);
                            metric_inline(ui, "FEES(M/T)", &format!("{:.0}/{:.0}bps", s.maker_rt_fee_bps, s.taker_rt_fee_bps), AMBER);
                            let q_col = if q.action == "LONG" { GREEN } else if q.action == "SHORT" { RED } else { TEXT_MUTED };
                            metric_inline(ui, "QUANT", &format!("{} ({:+.2})", q.action, q.score), q_col);
                            let est_rt_fee = if snap.config.prefer_maker_orders {
                                (s.maker_rt_fee_bps * 0.5) + (s.taker_rt_fee_bps * 0.5)
                            } else {
                                s.taker_rt_fee_bps
                            };
                            if est_rt_fee > 0.0 && snap.config.take_profit_bps <= est_rt_fee {
                                ui.label(
                                    RichText::new(format!(
                                        "⚠ TP +{:.0}bps <= Fee {:.0}bps!",
                                        snap.config.take_profit_bps, est_rt_fee
                                    ))
                                    .small()
                                    .strong()
                                    .color(RED),
                                );
                                if ui.small_button("Fix (🎯 Sniper)").clicked() {
                                    self.engine.apply_speed_preset(SpeedPreset::Fast);
                                }
                            }
                        });
                    });

                ui.add_space(6.0);
                // --- BOTTOM LEDGER TABS ---
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            self.bottom_tab == BottomTab::ClosedTrades,
                            format!("Win/Loss Trades ({})", snap.recent_closed_trades.len()),
                        )
                        .clicked()
                    {
                        self.bottom_tab = BottomTab::ClosedTrades;
                    }
                    if ui
                        .selectable_label(
                            self.bottom_tab == BottomTab::Executions,
                            format!("Executions ({})", snap.recent_executions.len()),
                        )
                        .clicked()
                    {
                        self.bottom_tab = BottomTab::Executions;
                    }
                    if ui
                        .selectable_label(self.bottom_tab == BottomTab::LiveTape, "Live Tape")
                        .clicked()
                    {
                        self.bottom_tab = BottomTab::LiveTape;
                    }
                    if ui
                        .selectable_label(self.bottom_tab == BottomTab::BotLog, "Bot Log")
                        .clicked()
                    {
                        self.bottom_tab = BottomTab::BotLog;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("↻ Reset Paper $12").clicked() {
                            self.reset_paper_amt = format!("{:.2}", snap.config.starting_bankroll_usd);
                            self.show_reset_paper = true;
                        }
                        if ui.small_button("⬇ Export CSV").clicked() {
                            let csv = self.engine.ledger.export_csv(snap.config.mode.as_str());
                            let out_path = self.data_dir.join(format!("kalshi_trades_{}.csv", snap.config.mode.as_str().to_lowercase()));
                            if fs::write(&out_path, csv).is_ok() {
                                self.engine.set_toast(format!("Exported CSV to {}", out_path.display()), false);
                            }
                        }
                    });
                });

                egui::Frame::new()
                    .fill(BG_PANEL)
                    .corner_radius(CornerRadius::same(6))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        egui::ScrollArea::both()
                            .id_salt("bottom_ledger_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                match self.bottom_tab {
                                BottomTab::ClosedTrades => {
                                    if snap.recent_closed_trades.is_empty() {
                                        ui.label(RichText::new("No closed trades yet. Click Start Bot or run a quick paper scalp!").size(12.5).color(TEXT_MUTED));
                                    } else {
                                        let avail_w = ui.available_width().max(800.0);
                                        let col_min = ((avail_w - 220.0) / 14.0).max(54.0);
                                        let col_gap = (avail_w / 68.0).clamp(12.0, 24.0);
                                        let static_realized_eq = snap.stats.starting_bankroll_usd + snap.stats.realized_net_pnl_usd;
                                        let mut running_eq = static_realized_eq;
                                        let mut eq_history = Vec::with_capacity(snap.recent_closed_trades.len());
                                        for t in &snap.recent_closed_trades {
                                            let snap_eq = if t.equity_snapshot_usd > 0.0 { t.equity_snapshot_usd } else { running_eq };
                                            eq_history.push(snap_eq);
                                            running_eq -= t.net_pnl_usd;
                                        }
                                        egui::Grid::new("closed_trades_grid")
                                            .striped(true)
                                            .min_col_width(col_min)
                                            .spacing([col_gap, 6.0])
                                            .show(ui, |ui| {
                                                for h in ["Date/Time", "Result", "Perp", "Side", "Exit Type", "Qty", "Entry → Exit", "Move", "Peak", "Hold", "Fees", "Net P&L", "Start Eq → End Eq", "Exit Reason"] {
                                                    ui.label(RichText::new(h).size(12.0).strong().color(TEXT_MUTED));
                                                }
                                                ui.end_row();
                                                for t in &snap.recent_closed_trades {
                                                    let rc = match t.result.as_str() {
                                                        "WIN" => GREEN,
                                                        "LOSS" => RED,
                                                        _ => AMBER,
                                                    };
                                                    let local_ts = t
                                                        .closed_at
                                                        .with_timezone(&chrono::Local)
                                                        .format("%m/%d %H:%M:%S")
                                                        .to_string();
                                                    let exit_style = if !t.exit_style.is_empty() {
                                                        t.exit_style.as_str()
                                                    } else if t.exit_reason.to_lowercase().contains("maker") {
                                                        "MAKER"
                                                    } else {
                                                        "TAKER"
                                                    };
                                                    let style_col = if exit_style.eq_ignore_ascii_case("MAKER") {
                                                        CYAN
                                                    } else {
                                                        AMBER
                                                    };
                                                    let pk = if t.peak_bps > 0.0 { t.peak_bps } else { t.move_bps.max(0.0) };
                                                    let (eq_txt, eq_col) = if t.entry_equity_usd > 0.0 && t.equity_snapshot_usd > 0.0 {
                                                        let col = if t.equity_snapshot_usd >= t.entry_equity_usd { GREEN } else { RED };
                                                        (format!("${:.2} → ${:.2}", t.entry_equity_usd, t.equity_snapshot_usd), col)
                                                    } else if t.equity_snapshot_usd > 0.0 {
                                                        (format!("${:.2}", t.equity_snapshot_usd), TEXT_PRI)
                                                    } else {
                                                        ("—".to_string(), TEXT_MUTED)
                                                    };
                                                    ui.label(RichText::new(local_ts).size(12.5).monospace().color(TEXT_MUTED));
                                                    ui.label(RichText::new(&t.result).size(12.5).strong().monospace().color(rc));
                                                    ui.horizontal(|ui| {
                                                        icons::draw_instrument_icon(ui, &t.ticker, 16.0);
                                                        ui.label(RichText::new(icons::short_symbol(&t.ticker)).size(12.5).strong().color(TEXT_PRI));
                                                    });
                                                    ui.label(RichText::new(&t.side).size(12.5).monospace().color(if t.side == "LONG" { GREEN } else { RED }));
                                                    ui.label(RichText::new(exit_style).size(12.5).strong().monospace().color(style_col));
                                                    ui.label(RichText::new(format!("{:.2}", t.qty)).size(12.5).monospace());
                                                    ui.label(RichText::new(format!("${:.4} → ${:.4}", t.entry_price, t.exit_price)).size(12.5).monospace());
                                                    ui.label(RichText::new(format!("{:+.1}bps", t.move_bps)).size(12.5).monospace().color(if t.move_bps >= 0.0 { GREEN } else { RED }));
                                                    ui.label(RichText::new(format!("+{:.1}bps", pk)).size(12.5).monospace().color(CYAN));
                                                    ui.label(RichText::new(format!("{:.0}s", t.hold_seconds)).size(12.5).monospace());
                                                    ui.label(RichText::new(format!("${:.4}", t.total_fees_usd)).size(12.5).monospace().color(TEXT_MUTED));
                                                    ui.label(RichText::new(format!("${:+.4}", t.net_pnl_usd)).size(12.5).strong().monospace().color(rc));
                                                    ui.label(RichText::new(eq_txt).size(12.5).strong().monospace().color(eq_col));
                                                    ui.label(RichText::new(&t.exit_reason).size(12.0).color(TEXT_MUTED));
                                                    ui.end_row();
                                                }
                                            });
                                    }
                                }
                                BottomTab::Executions => {
                                    let avail_w = ui.available_width().max(800.0);
                                    let col_min = ((avail_w - 180.0) / 11.0).max(62.0);
                                    let col_gap = (avail_w / 58.0).clamp(12.0, 24.0);
                                    let mut running_eq = snap.stats.starting_bankroll_usd + snap.stats.realized_net_pnl_usd;
                                    let mut closed_timeline: Vec<(i64, f64)> = Vec::with_capacity(snap.recent_closed_trades.len());
                                    for t in &snap.recent_closed_trades {
                                        let snap_eq = if t.equity_snapshot_usd > 0.0 { t.equity_snapshot_usd } else { running_eq };
                                        closed_timeline.push((t.closed_at.timestamp_millis(), snap_eq));
                                        running_eq -= t.net_pnl_usd;
                                    }
                                    egui::Grid::new("execs_grid").striped(true).min_col_width(col_min).spacing([col_gap, 6.0]).show(ui, |ui| {
                                        for h in ["Date/Time", "Mode", "Action", "Perp", "Side", "Style", "Qty", "Price", "Fee", "Equity", "Reason"] {
                                            ui.label(RichText::new(h).size(12.0).strong().color(TEXT_MUTED));
                                        }
                                        ui.end_row();
                                        for e in &snap.recent_executions {
                                            let local_ts = e
                                                .timestamp
                                                .with_timezone(&chrono::Local)
                                                .format("%m/%d %H:%M:%S")
                                                .to_string();
                                            let e_ms = e.timestamp.timestamp_millis();
                                            let eq_val = closed_timeline
                                                .iter()
                                                .find(|(ts, _)| *ts <= e_ms)
                                                .map(|(_, v)| *v)
                                                .unwrap_or(running_eq);
                                            ui.label(RichText::new(local_ts).size(12.5).monospace().color(TEXT_MUTED));
                                            ui.label(RichText::new(&e.mode).size(12.5).monospace());
                                            ui.label(RichText::new(&e.action).size(12.5).monospace());
                                            ui.horizontal(|ui| {
                                                icons::draw_instrument_icon(ui, &e.ticker, 16.0);
                                                ui.label(RichText::new(icons::short_symbol(&e.ticker)).size(12.5).strong().color(TEXT_PRI));
                                            });
                                            ui.label(RichText::new(&e.side).size(12.5).monospace().color(if e.side == "LONG" { GREEN } else { RED }));
                                            ui.label(RichText::new(&e.style).size(12.5).monospace());
                                            ui.label(RichText::new(format!("{:.2}", e.qty)).size(12.5).monospace());
                                            ui.label(RichText::new(format!("${:.4}", e.price)).size(12.5).monospace());
                                            ui.label(RichText::new(format!("${:.4}", e.fee_usd)).size(12.5).monospace());
                                            ui.label(RichText::new(format!("${:.4}", eq_val)).size(12.5).strong().monospace().color(TEXT_PRI));
                                            ui.label(RichText::new(&e.trigger_reason).size(12.0).color(TEXT_MUTED));
                                            ui.end_row();
                                        }
                                    });
                                }
                                BottomTab::LiveTape => {
                                    egui::Grid::new("tape_grid").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                                        for h in ["Time", "Taker Side", "Price", "Qty"] {
                                            ui.label(RichText::new(h).small().strong().color(TEXT_MUTED));
                                        }
                                        ui.end_row();
                                        for tr in snap.recent_trades.iter().take(25) {
                                            let is_buy = tr.taker_side.eq_ignore_ascii_case("bid");
                                            ui.label(RichText::new(&tr.created_time).small().monospace().color(TEXT_MUTED));
                                            ui.label(RichText::new(if is_buy { "BUY (BID)" } else { "SELL (ASK)" }).small().strong().monospace().color(if is_buy { GREEN } else { RED }));
                                            ui.label(RichText::new(format!("${}", tr.price)).small().monospace());
                                            ui.label(RichText::new(&tr.count).small().monospace());
                                            ui.end_row();
                                        }
                                    });
                                }
                                BottomTab::BotLog => {
                                    for l in snap.logs.iter().take(100) {
                                        let col = match l.level.as_str() {
                                            "ERROR" => RED,
                                            "WARN" => AMBER,
                                            "TRADE" => GREEN,
                                            "AI" => PURPLE,
                                            _ => TEXT_MUTED,
                                        };
                                        ui.label(
                                            RichText::new(format!(
                                                "[{}] [{}] {}",
                                                l.ts.with_timezone(&chrono::Local).format("%m/%d %H:%M:%S"),
                                                l.level,
                                                l.message
                                            ))
                                            .small()
                                            .monospace()
                                            .color(col),
                                        );
                                    }
                                }
                                }
                            });
                    });
            });
        tv_rect
    }

    fn render_settings_window(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        let mut close_requested = false;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("kalshi_settings_viewport"),
            egui::ViewportBuilder::default()
                .with_title("⚙ Kalshi Perps & Local Ollama Settings")
                .with_inner_size([620.0, 700.0])
                .with_min_inner_size([480.0, 420.0]),
            |ctx, _class| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    close_requested = true;
                }
                egui::TopBottomPanel::bottom("settings_footer_panel")
                    .frame(
                        egui::Frame::new()
                            .fill(BG_PANEL)
                            .inner_margin(egui::Margin::symmetric(12, 8)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("💾 Save & Apply")
                                            .strong()
                                            .color(Color32::BLACK),
                                    )
                                    .fill(GREEN),
                                )
                                .clicked()
                            {
                                self.settings_draft.active_ticker =
                                    snap.config.active_ticker.clone();
                                match self.engine.cfg_store.save(&self.settings_draft) {
                                    Ok(_) => {
                                        self.engine.reload_clients();
                                        self.engine
                                            .set_toast("Settings saved & applied!", false);
                                        close_requested = true;
                                    }
                                    Err(e) => self
                                        .engine
                                        .set_toast(format!("Save error: {}", e), true),
                                }
                            }
                            if ui.button("Cancel").clicked() {
                                close_requested = true;
                            }
                        });
                    });
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG_PANEL).inner_margin(egui::Margin::same(12)))
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::CollapsingHeader::new(
                        RichText::new("⚡ Quick JSON Settings Patch (Paste & Apply)")
                            .strong()
                            .color(CYAN),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Paste a JSON array [...] or object {...} to update tuning settings instantly. Your Kalshi API keys are protected and never overwritten.",
                            )
                            .small()
                            .color(TEXT_MUTED),
                        );
                        ui.add(
                            egui::TextEdit::multiline(&mut self.json_patch_input)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .code_editor()
                                .hint_text(r#"[{"take_profit_bps": 40}, {"stop_loss_bps": 25}, {"trailing_stop_bps": 0}]"#),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("⚡ Apply JSON & Save")
                                            .strong()
                                            .color(Color32::BLACK),
                                    )
                                    .fill(CYAN),
                                )
                                .clicked()
                            {
                                match self.settings_draft.apply_json_patch(&self.json_patch_input) {
                                    Ok(count) => match self.engine.cfg_store.save(&self.settings_draft) {
                                        Ok(_) => {
                                            self.engine.reload_clients();
                                            let msg = format!("Applied & saved {} setting(s) from JSON!", count);
                                            self.json_patch_status = (msg.clone(), false);
                                            self.engine.set_toast(msg, false);
                                        }
                                        Err(e) => {
                                            self.json_patch_status = (format!("Save error: {}", e), true);
                                        }
                                    },
                                    Err(e) => {
                                        self.json_patch_status = (format!("{}", e), true);
                                    }
                                }
                            }
                            if ui.button("📋 Copy Current Tuning JSON").clicked() {
                                let exported = self.settings_draft.export_tuning_json();
                                ctx.copy_text(exported);
                                self.json_patch_status = (
                                    "Copied current tuning JSON to clipboard (API keys excluded).".into(),
                                    false,
                                );
                            }
                            if ui.button("Clear").clicked() {
                                self.json_patch_input.clear();
                                self.json_patch_status = (String::new(), false);
                            }
                        });
                        if !self.json_patch_status.0.is_empty() {
                            ui.label(
                                RichText::new(&self.json_patch_status.0)
                                    .small()
                                    .color(if self.json_patch_status.1 { RED } else { GREEN }),
                            );
                        }
                    });
                    ui.separator();
                    ui.heading("1. Kalshi Perps API (/trade-api/v2/margin/*)");
                    ui.horizontal(|ui| {
                        ui.label("Execution Mode:");
                        for m in [TradingMode::Paper, TradingMode::Demo, TradingMode::Live] {
                            ui.selectable_value(&mut self.settings_draft.mode, m, m.as_str());
                        }
                    });
                    if self.settings_draft.mode == TradingMode::Live {
                        ui.label(
                            RichText::new("⚠ LIVE MODE uses real money on Kalshi Perps! Double-check risk limits below.")
                                .small()
                                .color(RED),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.label("API Key ID:");
                        ui.text_edit_singleline(&mut self.settings_draft.kalshi_api_key_id);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Private Key Path (.pem):");
                        ui.text_edit_singleline(&mut self.settings_draft.kalshi_private_key_path);
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Inline Private Key PEM (Ed25519/RSA):").small().color(TEXT_MUTED));
                        let has_key = !self.settings_draft.kalshi_private_key_pem.trim().is_empty();
                        if has_key {
                            ui.label(RichText::new("🔒 Hidden for safety").small().color(GREEN));
                        }
                        if ui
                            .small_button(if self.show_pem_editor { "Hide Key" } else { "Show / Edit Key" })
                            .clicked()
                        {
                            self.show_pem_editor = !self.show_pem_editor;
                        }
                    });
                    if self.show_pem_editor || self.settings_draft.kalshi_private_key_pem.trim().is_empty() {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.settings_draft.kalshi_private_key_pem)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Test Kalshi Perps API").clicked() {
                            let mut save_cfg = self.settings_draft.clone();
                            save_cfg.active_ticker = snap.config.active_ticker.clone();
                            let _ = self.engine.cfg_store.save(&save_cfg);
                            self.engine.reload_clients();
                            let eng = self.engine.clone();
                            self.kalshi_test_status = "Testing /margin/balance...".into();
                            self.rt.spawn(async move {
                                match eng.sync_margin_account().await {
                                    Ok(bal) => eng.set_toast(format!("Kalshi Auth OK! Settled: ${}", bal.settled_funds), false),
                                    Err(e) => eng.set_toast(format!("Kalshi Auth Error: {}", e), true),
                                }
                            });
                        }
                        if snap.kalshi_auth_ok {
                            ui.label(RichText::new(format!("✓ Key loaded ({})", snap.kalshi_key_algo)).small().color(GREEN));
                        }
                    });

                    ui.separator();
                    ui.heading("2. Local Ollama AI");
                    ui.horizontal(|ui| {
                        ui.label("Ollama URL:");
                        ui.text_edit_singleline(&mut self.settings_draft.ollama_url);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Model:");
                        ui.text_edit_singleline(&mut self.settings_draft.ollama_model);
                        if ui.button("Test Ollama").clicked() {
                            let mut save_cfg = self.settings_draft.clone();
                            save_cfg.active_ticker = snap.config.active_ticker.clone();
                            let _ = self.engine.cfg_store.save(&save_cfg);
                            self.engine.reload_clients();
                            let eng = self.engine.clone();
                            self.rt.spawn(async move {
                                match eng.check_ollama().await {
                                    Ok(m) => eng.set_toast(format!("Ollama connected ({} models)", m.len()), false),
                                    Err(e) => eng.set_toast(format!("Ollama error: {}", e), true),
                                }
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Timeout (sec):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.ollama_timeout_sec).range(5..=120));
                        ui.label("Call Interval (sec):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.ai_call_interval_sec).range(2..=60));
                        ui.label("Min Conf:");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.min_ai_confidence).speed(0.01).range(0.1..=0.99));
                    });

                    ui.separator();
                    ui.heading("3. $12 Micro-Bankroll Risk & Scalping Targets");
                    egui::Grid::new("settings_risk_grid").spacing([12.0, 6.0]).show(ui, |ui| {
                        ui.label("Starting Bankroll ($):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.starting_bankroll_usd).speed(0.5).range(1.0..=100000.0));
                        ui.label("Live Equity / Trade (%):");
                        ui.add(
                            egui::DragValue::new(&mut self.settings_draft.equity_pct_per_trade)
                                .speed(1.0)
                                .range(1.0..=100.0)
                                .suffix("%"),
                        );
                        ui.end_row();

                        ui.label("Max Total Margin ($):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.max_total_margin_usd).speed(0.5).range(0.5..=50000.0));
                        ui.label("Max Leverage (x):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.max_leverage).speed(0.1).range(1.0..=20.0));
                        ui.end_row();

                        ui.label("Max Daily Loss ($):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.max_daily_loss_usd).speed(0.25).range(0.5..=10000.0));
                        ui.end_row();

                        ui.label("Take Profit (bps):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.take_profit_bps).speed(1.0).range(2.0..=500.0));
                        ui.label("Stop Loss (bps):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.stop_loss_bps).speed(1.0).range(2.0..=500.0));
                        ui.end_row();

                        ui.label("Trailing Stop (bps):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.trailing_stop_bps).speed(1.0).range(0.0..=300.0));
                        ui.label("Max Hold (sec):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.max_hold_seconds).range(0..=3600).suffix("s (0=OFF)"));
                        ui.end_row();

                        ui.label("Poll Loop (ms):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.poll_interval_ms).speed(25).range(200..=5000));
                        ui.label("Cooldown (sec):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.cooldown_seconds).range(1..=120));
                        ui.end_row();

                        ui.label("Signal Thresh:");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.signal_threshold).speed(0.01).range(0.05..=0.80));
                        ui.label("Max Spread (bps):");
                        ui.add(egui::DragValue::new(&mut self.settings_draft.max_spread_bps).speed(1.0).range(1.0..=200.0));
                        ui.end_row();
                    });
                    ui.checkbox(&mut self.settings_draft.prefer_maker_orders, "Prefer Maker Post-Only Orders (unchecked = instant Taker IOC fills)");

                    ui.separator();
                    ui.heading("4. GitHub Auto-Updater");
                    ui.horizontal(|ui| {
                        if ui.button("Check GitHub Updates").clicked() {
                            let eng = self.engine.clone();
                            self.rt.spawn(async move {
                                match eng.check_updates().await {
                                    Ok(info) => {
                                        if info.update_available {
                                            eng.set_toast(format!("Update v{} available!", info.latest_version), false);
                                        } else {
                                            eng.set_toast(format!("Up to date (v{})", info.current_version), false);
                                        }
                                    }
                                    Err(e) => eng.set_toast(format!("Update check failed: {}", e), true),
                                }
                            });
                        }
                        if let Some(ref u) = snap.update_info {
                            ui.label(
                                RichText::new(if u.update_available {
                                    format!("New release: v{} → v{}", u.current_version, u.latest_version)
                                } else {
                                    format!("Up to date (v{})", u.current_version)
                                })
                                .small()
                                .color(if u.update_available { GREEN } else { TEXT_MUTED }),
                            );
                        }
                    });

                    ui.separator();
                    ui.heading("5. Voice Synth Engine (Kokoro-82M 100% Offline)");
                    ui.label(
                        RichText::new(
                            "Kokoro-82M synthesizes natural human speech completely offline (falls back cleanly while installing).",
                        )
                        .small()
                        .color(TEXT_MUTED),
                    );
                    ui.checkbox(
                        &mut self.settings_draft.voice_enabled,
                        "Enable Neural AI Voice Alerts (Trade opens, Win/Loss P&L, Stop-Loss/Kill Switch, High-Conf AI & Updates)",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Voice Synth Engine:");
                        let eng_label = crate::voice::AVAILABLE_ENGINES
                            .iter()
                            .find(|(id, _)| *id == self.settings_draft.voice_engine)
                            .map(|(_, lbl)| *lbl)
                            .unwrap_or("Kokoro-82M Neural Human Voice (100% Offline)");
                        egui::ComboBox::from_id_salt("voice_engine_select")
                            .selected_text(eng_label)
                            .width(320.0)
                            .show_ui(ui, |ui| {
                                for (id, label) in crate::voice::AVAILABLE_ENGINES {
                                    ui.selectable_value(
                                        &mut self.settings_draft.voice_engine,
                                        (*id).to_string(),
                                        *label,
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Neural Voice:");
                        let current_label = crate::voice::AVAILABLE_VOICES
                            .iter()
                            .find(|(id, _)| *id == self.settings_draft.voice_name)
                            .map(|(_, lbl)| *lbl)
                            .unwrap_or("Heart (US Female — Warm Studio)");
                        egui::ComboBox::from_id_salt("neural_voice_select")
                            .selected_text(current_label)
                            .width(230.0)
                            .show_ui(ui, |ui| {
                                for (id, label) in crate::voice::AVAILABLE_VOICES {
                                    ui.selectable_value(
                                        &mut self.settings_draft.voice_name,
                                        (*id).to_string(),
                                        *label,
                                    );
                                }
                            });
                        ui.label("Vol:");
                        ui.add(
                            egui::Slider::new(&mut self.settings_draft.voice_volume, 0.1..=1.2)
                                .fixed_decimals(2),
                        );
                        if ui.button("🔊 Test Voice").clicked() {
                            let _ = self.engine.cfg_store.update(|c| {
                                c.voice_engine = self.settings_draft.voice_engine.clone();
                                c.voice_name = self.settings_draft.voice_name.clone();
                                c.voice_volume = self.settings_draft.voice_volume;
                            });
                            self.engine.test_voice();
                            self.engine.set_toast("Playing Neural AI Voice test...", false);
                        }
                    });
                    let vstatus = self.engine.voice_status();
                    if !vstatus.is_empty() {
                        ui.label(
                            RichText::new(vstatus)
                                .small()
                                .color(if self.engine.voice_last_error().is_empty() { CYAN } else { AMBER }),
                        );
                    }
                    let verr = self.engine.voice_last_error();
                    if !verr.is_empty() {
                        ui.label(
                            RichText::new(format!("Voice status: {}", verr))
                                .small()
                                .color(RED),
                        );
                    }
                });
                    });
            },
        );
        if close_requested {
            self.show_settings = false;
        }
    }

    fn render_kill_confirm(&mut self, ctx: &egui::Context) {
        egui::Window::new("⚡ EMERGENCY KILL SWITCH")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("Stop automated trading and cancel ALL resting Kalshi /margin/orders?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Cancel Orders + FLATTEN ALL").strong().color(Color32::WHITE),
                            )
                            .fill(RED),
                        )
                        .clicked()
                    {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            let _ = eng.emergency_kill_switch(true).await;
                        });
                        self.show_kill_confirm = false;
                    }
                    if ui.button("Cancel Orders Only").clicked() {
                        let eng = self.engine.clone();
                        self.rt.spawn(async move {
                            let _ = eng.emergency_kill_switch(false).await;
                        });
                        self.show_kill_confirm = false;
                    }
                    if ui.button("Dismiss").clicked() {
                        self.show_kill_confirm = false;
                    }
                });
            });
    }

    fn render_live_start_confirm(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        egui::Window::new("⚠ Confirm LIVE Real-Money Perps Trading")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Start LIVE automated scalping on {} (Max Margin/Trade: ${:.2}, Max Hold: {}s)?",
                    snap.config.active_ticker,
                    snap.config.max_margin_per_trade_usd,
                    snap.config.max_hold_seconds
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Start LIVE Bot").strong().color(Color32::WHITE)).fill(RED))
                        .clicked()
                    {
                        if let Err(e) = self.engine.start_bot() {
                            self.engine.set_toast(e.to_string(), true);
                        }
                        self.show_live_start_confirm = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.show_live_start_confirm = false;
                    }
                });
            });
    }

    fn render_reset_paper_modal(&mut self, ctx: &egui::Context) {
        egui::Window::new("Reset Paper Margin Ledger")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Starting Bankroll ($ USD):");
                    ui.text_edit_singleline(&mut self.reset_paper_amt);
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Reset Paper Ledger").clicked() {
                        let amt = self.reset_paper_amt.trim().parse::<f64>().unwrap_or(12.0);
                        let _ = self.engine.ledger.reset_paper(amt);
                        self.engine.publish_snapshot();
                        self.engine.set_toast(format!("Paper ledger reset to ${:.2}", amt), false);
                        self.show_reset_paper = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.show_reset_paper = false;
                    }
                });
            });
    }

    fn render_update_modal(&mut self, ctx: &egui::Context, snap: &AppSnapshot) {
        let mut open = self.show_update_modal;
        let mut close_clicked = false;
        egui::Window::new("⬆ Software Update — Kalshi Perps AI Scalper")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Installed Version:").color(TEXT_MUTED));
                    ui.label(RichText::new(format!("v{}", APP_VERSION)).strong().monospace().size(14.0).color(CYAN));
                });

                ui.add_space(6.0);
                match &snap.update_info {
                    Some(info) if info.update_available => {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(16, 42, 28))
                            .corner_radius(CornerRadius::same(6))
                            .stroke(Stroke::new(1.0_f32, GREEN))
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "🎉 Update Available: v{} → v{}",
                                        info.current_version, info.latest_version
                                    ))
                                    .strong()
                                    .size(14.5)
                                    .color(GREEN),
                                );
                                if !info.notes.trim().is_empty() {
                                    ui.add_space(4.0);
                                    egui::ScrollArea::vertical()
                                        .max_height(120.0)
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(info.notes.trim()).small().color(TEXT_PRI));
                                        });
                                }
                            });

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if self.update_installing {
                                ui.label(RichText::new("⏳ Downloading & installing update...").strong().color(AMBER));
                            } else {
                                let install_btn = egui::Button::new(
                                    RichText::new(format!("⬆ Update Now to v{}", info.latest_version))
                                        .strong()
                                        .size(13.5)
                                        .color(Color32::BLACK),
                                )
                                .fill(GREEN)
                                .min_size(Vec2::new(170.0, 30.0));
                                if ui.add(install_btn).clicked() {
                                    self.update_installing = true;
                                    let eng = self.engine.clone();
                                    self.rt.spawn(async move {
                                        if let Err(e) = eng.apply_update().await {
                                            eng.set_toast(format!("Update failed: {}", e), true);
                                        }
                                    });
                                }
                            }
                            if !info.release_url.is_empty() && ui.button("Open Release Page").clicked() {
                                let _ = open::that(&info.release_url);
                            }
                            if ui.button("Later").clicked() {
                                close_clicked = true;
                            }
                        });
                    }
                    Some(info) => {
                        ui.label(
                            RichText::new(format!(
                                "✓ You're on the latest version (v{}).",
                                info.current_version
                            ))
                            .strong()
                            .size(13.5)
                            .color(GREEN),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("↻ Check Again").clicked() {
                                let eng = self.engine.clone();
                                self.rt.spawn(async move {
                                    match eng.check_updates().await {
                                        Ok(u) if u.update_available => {
                                            eng.set_toast(format!("Update v{} found!", u.latest_version), false);
                                        }
                                        Ok(u) => {
                                            eng.set_toast(format!("Up to date (v{})", u.current_version), false);
                                        }
                                        Err(e) => {
                                            eng.set_toast(format!("Update check failed: {}", e), true);
                                        }
                                    }
                                });
                            }
                            if ui.button("Close").clicked() {
                                close_clicked = true;
                            }
                        });
                    }
                    None => {
                        ui.label(RichText::new("Checking GitHub Releases for updates...").color(AMBER));
                        ui.add_space(8.0);
                        if ui.button("Close").clicked() {
                            close_clicked = true;
                        }
                    }
                }
            });
        self.show_update_modal = open && !close_clicked;
    }
}

fn apply_terminal_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_PANEL;
    visuals.panel_fill = BG_PANEL;
    visuals.extreme_bg_color = BG_CANVAS;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRI);
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(32, 44, 66);
    visuals.widgets.active.bg_fill = Color32::from_rgb(42, 58, 86);
    ctx.set_visuals(visuals);
}

fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().monospace().color(fg));
        });
}

fn kpi_card(ui: &mut egui::Ui, label: &str, val: &str, val_col: Color32, sub: &str) {
    egui::Frame::new()
        .fill(BG_PANEL)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(label).font(FontId::proportional(10.0)).color(TEXT_MUTED));
            ui.label(RichText::new(val).strong().size(16.0).monospace().color(val_col));
            ui.label(RichText::new(sub).font(FontId::proportional(10.5)).monospace().color(TEXT_MUTED));
        });
}

fn metric_inline(ui: &mut egui::Ui, k: &str, v: &str, col: Color32) {
    ui.label(RichText::new(format!("{}:", k)).small().color(TEXT_MUTED));
    ui.label(RichText::new(v).small().strong().monospace().color(col));
    ui.add_space(6.0);
}

fn ob_row(ui: &mut egui::Ui, price: f64, qty: f64, max_q: f64, col: Color32) {
    let frac = (qty / max_q).clamp(0.02, 1.0) as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 17.0), egui::Sense::hover());
    let bar_w = rect.width() * frac;
    let bar_rect = egui::Rect::from_min_size(
        egui::pos2(rect.max.x - bar_w, rect.min.y),
        Vec2::new(bar_w, rect.height()),
    );
    let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 34);
    ui.painter().rect_filled(bar_rect, 2.0, fill);
    ui.painter().text(
        egui::pos2(rect.min.x + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("${:.4}", price),
        FontId::monospace(11.5),
        col,
    );
    ui.painter().text(
        egui::pos2(rect.max.x - 4.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{:.2}", qty),
        FontId::monospace(11.5),
        TEXT_PRI,
    );
}

fn fmt_mmss(sec: f64) -> String {
    let s = sec.ceil().max(0.0) as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}
