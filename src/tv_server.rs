use crate::engine::Engine;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub const TV_PORT: u16 = 18421;

pub fn open_tv_window() {
    let url = format!("http://127.0.0.1:{}", TV_PORT);
    #[cfg(target_os = "windows")]
    {
        // Launch in frameless Edge/Chrome app-mode so it looks like a native TradingView window
        let edge = std::process::Command::new("msedge")
            .args([
                &format!("--app={}", url),
                "--window-size=1280,780",
            ])
            .spawn();
        if edge.is_ok() {
            return;
        }
        let chrome = std::process::Command::new("chrome")
            .args([
                &format!("--app={}", url),
                "--window-size=1280,780",
            ])
            .spawn();
        if chrome.is_ok() {
            return;
        }
    }
    let _ = open::that(url);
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
    reason: String,
}

#[derive(Serialize)]
struct ChartPayload {
    ticker: String,
    short_symbol: String,
    title: String,
    leverage: f64,
    ticks: Vec<ChartTickDto>,
    active_pos: Option<ActivePosDto>,
    pending: Option<PendingDto>,
    closed_trades: Vec<ClosedTradeDto>,
    setup: Option<SetupDto>,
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

fn build_payload(engine: &Engine) -> ChartPayload {
    let snap = engine.snapshot();
    let ticker = snap.config.active_ticker.clone();
    let short_symbol = short_sym(&ticker);
    let (title, leverage) = snap
        .active_market
        .as_ref()
        .map(|m| (m.title.clone(), m.leverage_estimate))
        .unwrap_or_else(|| (ticker.clone(), 1.0));

    let ticks: Vec<ChartTickDto> = snap
        .price_history
        .iter()
        .filter(|t| t.mid > 0.0)
        .map(|t| ChartTickDto {
            t: t.ts_sec,
            p: t.mid,
        })
        .collect();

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
            let sl_price = if is_long {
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
            reason: String::new(),
        })
        .or_else(|| {
            if snap.last_quant.action == "LONG" || snap.last_quant.action == "SHORT" {
                Some(SetupDto {
                    direction: snap.last_quant.action.clone(),
                    confidence: snap.last_quant.score.abs().clamp(0.0, 1.0),
                    reason: snap.last_quant.reason.clone(),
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
        ticks,
        active_pos,
        pending,
        closed_trades,
        setup,
    }
}

pub async fn start(engine: Engine) {
    let addr = format!("127.0.0.1:{}", TV_PORT);
    let listener = match TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(_) => return,
    };

    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            continue;
        };
        let eng = engine.clone();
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
                let payload = build_payload(&eng);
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
<title>Kalshi Perps AI Scalper — Live TradingView Chart</title>
<script src="https://unpkg.com/lightweight-charts@4.2.1/dist/lightweight-charts.standalone.production.js"></script>
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body { width: 100%; height: 100%; background: #131722; color: #d1d4dc; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; overflow: hidden; }
  #topbar {
    height: 44px; display: flex; align-items: center; gap: 12px; padding: 0 14px;
    background: #1e222d; border-bottom: 1px solid #2a2e39; font-size: 13px;
  }
  .sym { font-weight: 700; font-size: 16px; color: #fff; }
  .lev { background: #382a4e; color: #d8c6ff; padding: 2px 6px; border-radius: 4px; font-weight: 700; font-size: 11px; }
  .tf-group { display: flex; gap: 4px; margin-left: 8px; }
  .tf-btn {
    background: #2a2e39; color: #b2b5be; border: none; border-radius: 4px;
    padding: 4px 8px; cursor: pointer; font-size: 12px; font-weight: 600;
  }
  .tf-btn.active { background: #2962ff; color: #fff; }
  .pos-pill { margin-left: auto; padding: 4px 10px; border-radius: 5px; font-weight: 700; font-family: monospace; font-size: 12px; }
  .pos-win { background: rgba(38,166,154,0.2); color: #26a69a; border: 1px solid #26a69a; }
  .pos-loss { background: rgba(239,83,80,0.2); color: #ef5350; border: 1px solid #ef5350; }
  .live-dot { width: 8px; height: 8px; border-radius: 50%; background: #26a69a; display: inline-block; }
  #chart { width: 100%; height: calc(100% - 44px); }
</style>
</head>
<body>
<div id="topbar">
  <span class="live-dot"></span>
  <span class="sym" id="sym">Loading...</span>
  <span class="lev" id="lev">1x</span>
  <span id="title" style="color:#787b86;font-size:12px;"></span>
  <div class="tf-group">
    <button class="tf-btn" data-tf="5">5s</button>
    <button class="tf-btn active" data-tf="15">15s</button>
    <button class="tf-btn" data-tf="30">30s</button>
    <button class="tf-btn" data-tf="60">1m</button>
    <button class="tf-btn" data-tf="300">5m</button>
  </div>
  <span id="setup-badge" style="font-size:12px;font-weight:700;color:#f59e0b;"></span>
  <div id="pos-pill" class="pos-pill" style="display:none;"></div>
</div>
<div id="chart"></div>

<script>
let tfSecs = 15;
let lastTicker = "";
let priceLines = [];

const chartEl = document.getElementById('chart');
const chart = LightweightCharts.createChart(chartEl, {
  layout: { background: { type: 'solid', color: '#131722' }, textColor: '#d1d4dc' },
  grid: { vertLines: { color: '#1f2937' }, horzLines: { color: '#1f2937' } },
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

const ema9Series = chart.addLineSeries({ color: '#38bdf8', lineWidth: 1.5, title: 'EMA 9', priceLineVisible: false });
const ema21Series = chart.addLineSeries({ color: '#f59e0b', lineWidth: 1.5, title: 'EMA 21', priceLineVisible: false });

window.addEventListener('resize', () => {
  chart.applyOptions({ width: chartEl.clientWidth, height: chartEl.clientHeight });
});

document.querySelectorAll('.tf-btn').forEach(btn => {
  btn.addEventListener('click', () => {
    document.querySelectorAll('.tf-btn').forEach(b => b.classList.remove('active'));
    btn.classList.add('active');
    tfSecs = parseInt(btn.dataset.tf, 10);
    refresh();
  });
});

function buildCandles(ticks, step) {
  const map = new Map();
  for (const tk of ticks) {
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
    const res = await fetch('/api/chart');
    const data = await res.json();

    document.getElementById('sym').textContent = data.short_symbol || data.ticker;
    document.getElementById('lev').textContent = Math.round(data.leverage || 1) + 'x';
    document.getElementById('title').textContent = data.title || '';

    const candles = buildCandles(data.ticks || [], tfSecs);
    if (candles.length) {
      candleSeries.setData(candles);
      ema9Series.setData(calcEma(candles, 9));
      ema21Series.setData(calcEma(candles, 21));
      if (data.ticker !== lastTicker) {
        lastTicker = data.ticker;
        chart.timeScale().fitContent();
      }
    }

    // Price lines for Active Position & Pending Limit
    clearPriceLines();
    const posEl = document.getElementById('pos-pill');
    if (data.active_pos) {
      const p = data.active_pos;
      posEl.style.display = 'inline-block';
      posEl.className = 'pos-pill ' + (p.unrealized_pnl_usd >= 0 ? 'pos-win' : 'pos-loss');
      posEl.textContent = `${p.side} ${p.qty} | ${p.unrealized_bps >= 0 ? '+' : ''}${p.unrealized_bps.toFixed(1)} bps ($${p.unrealized_pnl_usd >= 0 ? '+' : ''}${p.unrealized_pnl_usd.toFixed(4)})`;

      priceLines.push(candleSeries.createPriceLine({ price: p.entry_price, color: '#f59e0b', lineWidth: 2, lineStyle: 0, title: `ENTRY ${p.side}` }));
      if (p.tp_price > 0) priceLines.push(candleSeries.createPriceLine({ price: p.tp_price, color: '#26a69a', lineWidth: 1.5, lineStyle: 2, title: 'TP' }));
      if (p.sl_price > 0) priceLines.push(candleSeries.createPriceLine({ price: p.sl_price, color: '#ef5350', lineWidth: 1.5, lineStyle: 2, title: 'SL' }));
    } else {
      posEl.style.display = 'none';
    }
    if (data.pending && data.pending.price > 0) {
      priceLines.push(candleSeries.createPriceLine({ price: data.pending.price, color: '#38bdf8', lineWidth: 1.5, lineStyle: 3, title: `LIMIT ${data.pending.side}` }));
    }

    // Trade & Bot Setup Markers directly on TradingView candles
    const markers = [];
    const minT = candles.length ? candles[0].time : 0;
    const maxT = candles.length ? candles[candles.length - 1].time : 0;

    if (data.active_pos && candles.length) {
      const p = data.active_pos;
      const t = Math.max(minT, Math.floor(p.opened_at / tfSecs) * tfSecs);
      const isLong = p.side === 'LONG';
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
        markers.push({
          time: et, position: isLong ? 'belowBar' : 'aboveBar',
          color: isLong ? '#26a69a' : '#ef5350',
          shape: isLong ? 'arrowUp' : 'arrowDown',
          text: isLong ? 'LONG' : 'SHORT',
        });
      }
      markers.push({
        time: Math.max(minT, ct), position: isLong ? 'aboveBar' : 'belowBar',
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
        text: `⚡ ${data.setup.direction} SETUP`,
      });
    } else {
      setupEl.textContent = '';
    }

    markers.sort((a, b) => a.time - b.time);
    candleSeries.setMarkers(markers);
  } catch (e) {}
}

refresh();
setInterval(refresh, 500);
</script>
</body>
</html>
"##;
