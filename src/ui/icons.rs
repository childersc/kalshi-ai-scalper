use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, RichText, Stroke, Vec2};

/// Converts a Kalshi perp ticker like "KXBTCPERP" or "BTC-PERP" into a clean
/// TradingView-style short symbol like "BTC", "ETH", "HYPE", "SP500", "NVDA".
pub fn short_symbol(ticker: &str) -> String {
    let mut s = ticker.trim().to_uppercase();
    if let Some(stripped) = s.strip_prefix("KX") {
        s = stripped.to_string();
    }
    if let Some(stripped) = s.strip_suffix("-PERP") {
        s = stripped.to_string();
    } else if let Some(stripped) = s.strip_suffix("PERP") {
        s = stripped.to_string();
    }
    if let Some(stripped) = s.strip_suffix("-USD") {
        s = stripped.to_string();
    } else if let Some(stripped) = s.strip_suffix("USD") {
        if s.len() > 3 {
            s = stripped.to_string();
        }
    }
    s.trim_matches('-').to_string()
}

struct IconStyle {
    bg: Color32,
    fg: Color32,
    glyph: &'static str,
    font_scale: f32,
}

fn style_for_symbol(sym: &str) -> IconStyle {
    match sym {
        "BTC" | "XBT" => IconStyle {
            bg: Color32::from_rgb(247, 147, 26),
            fg: Color32::WHITE,
            glyph: "₿",
            font_scale: 0.66,
        },
        "ETH" => IconStyle {
            bg: Color32::from_rgb(212, 220, 232),
            fg: Color32::from_rgb(20, 26, 36),
            glyph: "◆",
            font_scale: 0.66,
        },
        "HYPE" => IconStyle {
            bg: Color32::from_rgb(122, 245, 212),
            fg: Color32::from_rgb(12, 28, 30),
            glyph: "∞",
            font_scale: 0.72,
        },
        "SOL" => IconStyle {
            bg: Color32::from_rgb(18, 22, 34),
            fg: Color32::from_rgb(120, 230, 255),
            glyph: "≡",
            font_scale: 0.74,
        },
        "ZEC" => IconStyle {
            bg: Color32::from_rgb(236, 178, 46),
            fg: Color32::from_rgb(20, 18, 12),
            glyph: "Z",
            font_scale: 0.62,
        },
        "EWY" => IconStyle {
            bg: Color32::from_rgb(28, 46, 78),
            fg: Color32::from_rgb(234, 198, 78),
            glyph: "EW",
            font_scale: 0.44,
        },
        "XYZ100" | "NDX" | "QQQ" => IconStyle {
            bg: Color32::from_rgb(28, 48, 84),
            fg: Color32::from_rgb(245, 200, 56),
            glyph: "100",
            font_scale: 0.40,
        },
        "SP500" | "SPX" | "SPY" => IconStyle {
            bg: Color32::from_rgb(200, 18, 48),
            fg: Color32::WHITE,
            glyph: "S&P",
            font_scale: 0.38,
        },
        "ANT" => IconStyle {
            bg: Color32::from_rgb(236, 240, 246),
            fg: Color32::from_rgb(20, 24, 30),
            glyph: "A\\",
            font_scale: 0.48,
        },
        "NVDA" => IconStyle {
            bg: Color32::from_rgb(118, 185, 0),
            fg: Color32::WHITE,
            glyph: "N",
            font_scale: 0.62,
        },
        "NEAR" => IconStyle {
            bg: Color32::from_rgb(220, 226, 234),
            fg: Color32::from_rgb(20, 24, 30),
            glyph: "N",
            font_scale: 0.62,
        },
        "XMR" => IconStyle {
            bg: Color32::from_rgb(242, 104, 34),
            fg: Color32::WHITE,
            glyph: "M",
            font_scale: 0.60,
        },
        "XRP" => IconStyle {
            bg: Color32::from_rgb(206, 212, 222),
            fg: Color32::from_rgb(22, 26, 32),
            glyph: "✕",
            font_scale: 0.60,
        },
        "AAVE" => IconStyle {
            bg: Color32::from_rgb(66, 172, 202),
            fg: Color32::WHITE,
            glyph: "A",
            font_scale: 0.62,
        },
        "SPCX" => IconStyle {
            bg: Color32::from_rgb(22, 26, 36),
            fg: Color32::from_rgb(226, 232, 240),
            glyph: "X",
            font_scale: 0.60,
        },
        "SNDK" => IconStyle {
            bg: Color32::from_rgb(214, 24, 24),
            fg: Color32::WHITE,
            glyph: "S",
            font_scale: 0.62,
        },
        "MON" => IconStyle {
            bg: Color32::from_rgb(131, 110, 249),
            fg: Color32::from_rgb(18, 16, 34),
            glyph: "◆",
            font_scale: 0.62,
        },
        "GOOGL" | "GOOG" => IconStyle {
            bg: Color32::WHITE,
            fg: Color32::from_rgb(66, 133, 244),
            glyph: "G",
            font_scale: 0.64,
        },
        "TSLA" => IconStyle {
            bg: Color32::from_rgb(220, 38, 38),
            fg: Color32::WHITE,
            glyph: "T",
            font_scale: 0.62,
        },
        "AAPL" => IconStyle {
            bg: Color32::from_rgb(226, 232, 240),
            fg: Color32::from_rgb(20, 24, 30),
            glyph: "A",
            font_scale: 0.62,
        },
        "GOLD" | "XAU" => IconStyle {
            bg: Color32::from_rgb(234, 179, 8),
            fg: Color32::from_rgb(24, 20, 10),
            glyph: "Au",
            font_scale: 0.50,
        },
        "SILVER" | "XAG" => IconStyle {
            bg: Color32::from_rgb(148, 163, 184),
            fg: Color32::from_rgb(15, 23, 42),
            glyph: "Ag",
            font_scale: 0.50,
        },
        "DOGE" => IconStyle {
            bg: Color32::from_rgb(194, 166, 51),
            fg: Color32::WHITE,
            glyph: "Ð",
            font_scale: 0.64,
        },
        "LINK" => IconStyle {
            bg: Color32::from_rgb(42, 90, 218),
            fg: Color32::WHITE,
            glyph: "⬡",
            font_scale: 0.66,
        },
        "AVAX" => IconStyle {
            bg: Color32::from_rgb(232, 65, 66),
            fg: Color32::WHITE,
            glyph: "A",
            font_scale: 0.62,
        },
        "SUI" => IconStyle {
            bg: Color32::from_rgb(77, 162, 255),
            fg: Color32::WHITE,
            glyph: "S",
            font_scale: 0.62,
        },
        _ => {
            // Deterministic vibrant badge color for any other perp
            let hash = sym.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
            let palette = [
                Color32::from_rgb(56, 189, 248),
                Color32::from_rgb(168, 85, 247),
                Color32::from_rgb(34, 197, 94),
                Color32::from_rgb(245, 158, 11),
                Color32::from_rgb(236, 72, 153),
                Color32::from_rgb(20, 184, 166),
            ];
            let bg = palette[(hash as usize) % palette.len()];
            IconStyle {
                bg,
                fg: Color32::WHITE,
                glyph: "",
                font_scale: 0.54,
            }
        }
    }
}

/// Draws a crisp circular instrument badge icon (BTC, ETH, HYPE, SOL, NVDA, SP500, etc.)
pub fn draw_instrument_icon(ui: &mut egui::Ui, ticker: &str, size: f32) {
    let sym = short_symbol(ticker);
    let style = style_for_symbol(&sym);
    let (rect, _resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    let center: Pos2 = rect.center();
    let radius = size * 0.48;

    painter.circle_filled(center, radius, style.bg);
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
    );

    let fallback: String;
    let label = if style.glyph.is_empty() {
        fallback = sym.chars().take(2).collect();
        fallback.as_str()
    } else {
        style.glyph
    };

    painter.text(
        center,
        Align2::CENTER_CENTER,
        label,
        FontId::proportional((size * style.font_scale).max(7.5)),
        style.fg,
    );
}

/// Draws a compact dark-purple leverage badge pill like `10x`, `4x`, `2x`.
pub fn draw_leverage_pill(ui: &mut egui::Ui, leverage: f64) {
    let lev_txt = if leverage >= 1.5 {
        format!("{:.0}x", leverage.round())
    } else {
        "1x".to_string()
    };
    egui::Frame::new()
        .fill(Color32::from_rgb(56, 42, 78))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(4, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(lev_txt)
                    .size(10.5)
                    .strong()
                    .color(Color32::from_rgb(216, 198, 255)),
            );
        });
}
