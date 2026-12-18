use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReferencePrice {
    pub price: String,
    pub ts_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PerpMarket {
    pub ticker: String,
    pub title: String,
    pub underlying_ticker: String,
    pub asset_class: String,
    pub status: String,
    pub bid: String,
    pub ask: String,
    pub price: String,
    pub tick_size: String,
    pub minimum_quantity: String,
    pub fractional_trading_enabled: bool,
    pub leverage_estimate: f64,
    pub volume_24h_notional_value_dollars: String,
    pub open_interest: String,
    pub market_version: i64,
    pub reference_price: Option<ReferencePrice>,
}

impl PerpMarket {
    pub fn is_tradable(&self) -> bool {
        let s = self.status.to_lowercase();
        s == "active" || s == "open" || s.is_empty()
    }

    pub fn bid_f64(&self) -> f64 {
        parse_f64(&self.bid)
    }

    pub fn ask_f64(&self) -> f64 {
        parse_f64(&self.ask)
    }

    pub fn ref_price_f64(&self) -> f64 {
        self.reference_price
            .as_ref()
            .map(|r| parse_f64(&r.price))
            .unwrap_or(0.0)
    }

    pub fn vol_24h_usd(&self) -> f64 {
        parse_f64(&self.volume_24h_notional_value_dollars)
    }

    /// Returns the human-readable underlying asset price (e.g. $45,821 for KXBTCPERP)
    /// matching what Kalshi Pro displays, while keeping raw bid/ask for order placement.
    pub fn underlying_display_price(&self) -> f64 {
        let bid = self.bid_f64();
        let ref_px = self.ref_price_f64();
        // If Kalshi already supplies a full-scale reference price, use it directly
        if ref_px > 0.0 && bid > 0.0 && ref_px / bid > 2.0 {
            return ref_px;
        }
        let base = if bid > 0.0 { bid } else { parse_f64(&self.price) };
        if base <= 0.0 {
            return 0.0;
        }
        let t = self.ticker.to_uppercase();
        let scale = if t.contains("BTC") {
            10_000.0
        } else if t.contains("ETH") || t.contains("GOLD") || t.contains("XAU") {
            1_000.0
        } else if t.contains("USTECH") || t.contains("NAS100") || t.contains("NDX") {
            10_000.0
        } else if t.contains("US500") || t.contains("SP500") || t.contains("SPX") {
            500.0
        } else if t.contains("SILVER") || t.contains("XAG") || t.contains("MU") {
            10.0
        } else if t.contains("NVDA") {
            50.0
        } else {
            1.0
        };
        base * scale
    }

    pub fn format_underlying_price(&self) -> String {
        let p = self.underlying_display_price();
        if p <= 0.0 {
            "-".to_string()
        } else if p >= 1000.0 {
            format!("${:.0}", p)
        } else if p >= 100.0 {
            format!("${:.2}", p)
        } else {
            format!("${:.4}", p)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookLevel {
    pub price: f64,
    pub qty: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Orderbook {
    pub ticker: String,
    pub bids: Vec<BookLevel>, // Sorted best (highest) first
    pub asks: Vec<BookLevel>, // Sorted best (lowest) first
    pub best_bid: f64,
    pub best_ask: f64,
    pub mid_price: f64,
    pub spread: f64,
    pub spread_bps: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawOrderbookPayload {
    pub bids: Vec<Vec<serde_json::Value>>,
    pub asks: Vec<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PerpTrade {
    pub trade_id: String,
    pub ticker: String,
    pub count: String,
    pub price: String,
    pub taker_side: String,
    pub created_time: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SubaccountBalance {
    pub subaccount: i32,
    pub available_balance: String,
    pub account_equity: String,
    pub maintenance_margin: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarginBalanceResponse {
    pub settled_funds: String,
    pub subaccount_balances: Vec<SubaccountBalance>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarginPosition {
    pub subaccount: i32,
    pub subaccount_type: String,
    pub market_ticker: String,
    pub position: String, // Positive = LONG, Negative = SHORT
    pub entry_price: String,
    pub unrealized_pnl: String,
    pub fees: String,
    pub is_portfolio: bool,
    pub margin_used: String,
    pub roe: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarginFeeTiersResponse {
    pub maker_fee_rates: HashMap<String, f64>,
    pub taker_fee_rates: HashMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateMarginOrderRequest {
    pub client_order_id: String,
    pub ticker: String,
    pub side: String, // "bid" or "ask"
    pub count: String,
    pub price: String,
    pub time_in_force: String,
    pub self_trade_prevention_type: String,
    pub post_only: bool,
    pub cancel_order_on_pause: bool,
    pub reduce_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiration_time: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market_version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subaccount: Option<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarginOrderResponse {
    pub order_id: String,
    pub client_order_id: String,
    pub ticker: String,
    pub side: String,
    pub status: String,
    pub fill_count: String,
    pub remaining_count: String,
    pub average_fill_price: String,
    pub average_fee_paid: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarginFill {
    pub fill_id: String,
    pub order_id: String,
    pub ticker: String,
    pub side: String,
    pub count: String,
    pub price: String,
    pub fee: String,
    pub created_time: String,
}

pub fn parse_f64(s: &str) -> f64 {
    s.trim().parse::<f64>().unwrap_or(0.0)
}

fn json_val_f64(v: &serde_json::Value) -> f64 {
    match v {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => parse_f64(s),
        _ => 0.0,
    }
}

pub fn normalize_perp_orderbook(ticker: &str, raw: &RawOrderbookPayload) -> Orderbook {
    let mut bids: Vec<BookLevel> = raw
        .bids
        .iter()
        .filter(|pair| pair.len() >= 2)
        .map(|pair| BookLevel {
            price: json_val_f64(&pair[0]),
            qty: json_val_f64(&pair[1]),
        })
        .filter(|l| l.price > 0.0 && l.qty > 0.0)
        .collect();
    bids.sort_by(|a, b| b.price.total_cmp(&a.price));

    let mut asks: Vec<BookLevel> = raw
        .asks
        .iter()
        .filter(|pair| pair.len() >= 2)
        .map(|pair| BookLevel {
            price: json_val_f64(&pair[0]),
            qty: json_val_f64(&pair[1]),
        })
        .filter(|l| l.price > 0.0 && l.qty > 0.0)
        .collect();
    asks.sort_by(|a, b| a.price.total_cmp(&b.price));

    let best_bid = bids.first().map(|l| l.price).unwrap_or(0.0);
    let best_ask = asks.first().map(|l| l.price).unwrap_or(0.0);
    let (mid_price, spread, spread_bps) = if best_bid > 0.0 && best_ask > 0.0 {
        let mid = ((best_bid + best_ask) * 0.5 * 1_000_000.0).round() / 1_000_000.0;
        let sp = ((best_ask - best_bid) * 1_000_000.0).round() / 1_000_000.0;
        let sp_bps = if mid > 0.0 {
            ((sp / mid) * 1_000_000.0).round() / 100.0
        } else {
            0.0
        };
        (mid, sp, sp_bps)
    } else {
        (0.0, 0.0, 0.0)
    };

    Orderbook {
        ticker: ticker.to_string(),
        bids,
        asks,
        best_bid,
        best_ask,
        mid_price,
        spread,
        spread_bps,
    }
}

pub fn tick_decimals(tick_size: &str) -> usize {
    let s = tick_size.trim();
    if let Some(idx) = s.find('.') {
        s[idx + 1..].trim_end_matches('0').len().max(2)
    } else {
        4
    }
}

pub fn snap_tick(price: f64, tick_size: &str) -> f64 {
    let tick = parse_f64(tick_size);
    if tick <= 0.0 || price <= 0.0 {
        return (price * 10_000.0).round() / 10_000.0;
    }
    let snapped = (price / tick).round() * tick;
    let dec = tick_decimals(tick_size);
    let pow = 10f64.powi(dec as i32);
    (snapped * pow).round() / pow
}

pub fn format_price_for_tick(price: f64, tick_size: &str) -> String {
    let snapped = snap_tick(price, tick_size);
    let dec = tick_decimals(tick_size);
    format!("{:.*}", dec, snapped)
}

pub fn snap_quantity(qty: f64, min_qty_str: &str, fractional_enabled: bool) -> f64 {
    let min_qty = parse_f64(min_qty_str).max(if fractional_enabled { 0.01 } else { 1.0 });
    if qty < min_qty {
        return 0.0;
    }
    if !fractional_enabled {
        return qty.floor().max(min_qty);
    }
    let step = min_qty;
    let snapped = (qty / step).floor() * step;
    (snapped * 100.0).round() / 100.0
}

pub fn format_count(qty: f64) -> String {
    format!("{:.2}", qty)
}

pub fn estimate_perp_fee_usd(qty: f64, price: f64, fee_bps: f64) -> f64 {
    let raw = qty * price * (fee_bps / 10_000.0);
    (raw * 1_000_000.0).round() / 1_000_000.0
}

pub fn new_client_order_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn tradingview_url_for_perp(ticker: &str, market: Option<&PerpMarket>) -> String {
    let t = ticker.to_uppercase();
    let underlying = market
        .map(|m| m.underlying_ticker.to_uppercase())
        .unwrap_or_default();
    let sym = match t.as_str() {
        "KXBTCPERP" => "BINANCE:BTCUSDT".to_string(),
        "KXETHPERP" => "BINANCE:ETHUSDT".to_string(),
        "KXSOLPERP" => "BINANCE:SOLUSDT".to_string(),
        "KXXRPPERP" => "BINANCE:XRPUSDT".to_string(),
        "KXDOGEPERP" => "BINANCE:DOGEUSDT".to_string(),
        "KXGOLDPERP" => "OANDA:XAUUSD".to_string(),
        "KXSILVERPERP" => "OANDA:XAGUSD".to_string(),
        "KXOILPERP" => "TVC:USOIL".to_string(),
        "KXSPXPERP" => "SP:SPX".to_string(),
        "KXNDXPERP" => "NASDAQ:NDX".to_string(),
        _ => {
            if !underlying.is_empty() {
                underlying
            } else {
                t.trim_start_matches("KX")
                    .trim_end_matches("PERP")
                    .to_string()
            }
        }
    };
    format!("https://www.tradingview.com/chart/?symbol={}", sym)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_perp_orderbook_and_fees() {
        let raw = RawOrderbookPayload {
            bids: vec![
                vec![json!("4.7400"), json!("10.00")],
                vec![json!("4.7500"), json!("25.00")],
            ],
            asks: vec![
                vec![json!("4.7600"), json!("20.00")],
                vec![json!("4.7510"), json!("15.00")],
            ],
        };
        let ob = normalize_perp_orderbook("KXBTCPERP", &raw);
        assert!((ob.best_bid - 4.7500).abs() < 1e-9);
        assert!((ob.best_ask - 4.7510).abs() < 1e-9);
        assert!(ob.spread_bps > 2.0 && ob.spread_bps < 2.2);

        let fee = estimate_perp_fee_usd(2.0, 4.75, 12.0);
        assert!((fee - 0.0114).abs() < 1e-6);
        assert_eq!(format_price_for_tick(4.75126, "0.0001"), "4.7513");
        assert!((snap_quantity(2.7, "1.00", false) - 2.0).abs() < 1e-9);
        assert!((snap_quantity(1.547, "0.01", true) - 1.54).abs() < 1e-9);
    }
}
