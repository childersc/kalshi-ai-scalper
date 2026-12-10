# Kalshi Perps AI Scalper v3.0.0 (Native Windows Desktop App)

A **100% native, GPU-accelerated Windows x64 desktop trading terminal** written in **Rust (`eframe`/`egui` + `egui_plot` + `tokio`)** for scalping **Kalshi Perpetuals (`/trade-api/v2/margin/*`)** using your **local Ollama** AI models, tuned for a **$12 collateral bankroll**.

**Zero browser. Zero localhost web server. Zero Electron. Single native `.exe`.**

## Key Highlights (v3.0.0 Complete Native Rewrite)

- **True Native Windows GUI (60 FPS GPU-rendered)**: Instant startup, smooth real-time `egui_plot` live price chart with **Entry / TP / SL** lines, depth orderbook ladder, Equity Curve, and optional **Open TradingView** browser button.
- **Dedicated 200ms Position Guardian**: Runs on its own async Tokio task completely independent of the UI, chart ticker, and Ollama — **monitors and auto-closes EVERY open position across ALL Perps tickers** on TP, SL, Trailing Stop, or Max-Hold Time-Stop (plus auto-reconciles if closed externally on Kalshi).
- **Sub-Second Pooled HTTP/2 Execution**: Concurrent market + orderbook + tape polling (`200ms` Turbo / `350ms` Fast / `750ms` Balanced) with 1-click Speed Presets and 1-click **`Hold Max: 15s | 30s | 60s | 3m`** pills.
- **Zero-Latency Local Ollama Integration**: Compact prompt + `think: false` + `keep_alive: "10m"`, cached directional bias execution (0ms entry when AI bias agrees with quant), smart model auto-selection that avoids slow vision (`-vl`) models, plus **Quant Only (0ms AI)** mode.
- **Full Kalshi Perps (`/margin/*`) API**: Auto-detects Ed25519 and RSA-PSS SHA-256 PEM keys, live `/margin/balance`, `/margin/positions`, `/margin/fee_tiers`, `/margin/orders`, and **Emergency Kill Switch** (`DELETE /margin/orders` + Flatten All).
- **Win / Loss Execution Ledger + Built-in Auto-Updater**: Persists `data/config.json` & `data/perps_ledger.json` (backwards-compatible with v2.x), exports CSV, and updates itself in 1 click from GitHub Releases.

## Quick Start (Windows)

1. Download **`KalshiAIScalper.exe`** from [Releases](https://github.com/childersc/kalshi-ai-scalper/releases/latest).
2. Double-click `KalshiAIScalper.exe` — launches directly as a native Windows desktop app (defaults to safe **$12 PAPER** mode on live Kalshi Perps data).
3. For fast local AI scalping with Ollama, run: `ollama pull qwen2.5:3b` (or switch the Strategy dropdown to **Quant Only (0ms AI)**).
