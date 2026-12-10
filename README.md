# Kalshi Perps AI Scalper (`v2.1.0`)

A standalone, zero-dependency Windows x64 AI scalping terminal built natively for **Kalshi's Perpetual Futures (Perps / Margin) API (`/trade-api/v2/margin/*`)** and your **local Ollama** models — featuring embedded **TradingView Live Charts with Position Overlays**, a **Live Trade Auto-Close Countdown Timer**, **Win/Loss Execution Tracking**, and a **Built-In GitHub Auto-Updater**.

---

## Key Features

- **100% Native Kalshi Perps (`/trade-api/v2/margin/*`)**:
  - Browse and scalp all **150 live Kalshi Perps** across Crypto (`KXBTCPERP`, `KXETHPERP`, `KXSOLPERP`), Equities (`KXNVDAPERP`, `KXAAPLPERP`, `KXAMDPERP`), Indices (`KXUSTECH100PERP`, `KXUS500PERP`), Metals (`KXGOLDPERP`, `KXSILVERPERP`), FX, and Energy.
  - Native `POST /margin/orders`, `DELETE /margin/orders/{id}`, `DELETE /margin/orders` (Kill Switch), `GET /margin/balance`, `GET /margin/positions`, `GET /margin/risk`, and `GET /margin/fee_tiers`.
  - Auto-detects both **Ed25519** and **RSA-PSS SHA-256** private keys.
- **TradingView Live Chart + Position Overlays**:
  - **TradingView Live + Pos**: Embedded TradingView Lightweight Charts plotting live Kalshi Perps Bid/Ask/Mid ticks with live horizontal **Entry**, **Take-Profit**, **Stop-Loss**, and **Trailing Stop** price lines plus **LONG / SHORT / EXIT execution markers** right on the chart!
  - **TradingView Full**: 1-click full TradingView Advanced Real-Time Chart auto-mapped to the selected Perp's underlying symbol.
  - **Equity Curve**: Live TradingView area chart of your `$12.00` account equity over time.
- **Live Trade Close Countdown Timer**:
  - Real-time ticking countdown bar in both the Top Bar (`⏱ CLOSE IN 02:41`) and Active Position card showing exact seconds remaining until auto-close (turning amber under 30s and pulsing red under 10s).
- **Local Ollama AI Brain + Live Heartbeat Strip**:
  - Auto-detects your locally installed Ollama models (`GET http://127.0.0.1:11434/api/tags`) and auto-selects an installed model if the default isn't pulled.
  - Always-visible **Live Heartbeat & Pipeline Strip** (`Tick #N`, exact quant score vs. trigger threshold, Ollama status/errors) + 1-click **`⚡ Ask Ollama Now`** button and **Signal Sensitivity selector** (`Active 0.10` / `Balanced 0.16` / `Conservative 0.28`).
- **Built-In GitHub Auto-Updater**:
  - Automatically checks `https://github.com/childersc/kalshi-ai-scalper/releases` on startup.
  - Click **`⬆ Update vX.Y.Z`** to download the latest `KalshiAIScalper.exe`, atomically swap the executable, and relaunch automatically!
- **$12 Micro-Bankroll Guardrails & Win/Loss Ledger**:
  - `$4.00` max margin/trade, `$8.00` max total margin, `3.0x` leverage cap, `$3.00` daily max-loss stop, 3-consecutive-loss auto-halt.
  - Tracks every execution, closed trade, Wins/Losses, Win Rate %, Move (bps), Kalshi Fees, Net P&L, Profit Factor, Max Drawdown, and CSV Export.

---

## Quick Start on Windows

1. Start **Ollama** locally (`ollama pull qwen2.5:7b` or `ollama pull llama3.2`).
2. Download **`KalshiAIScalper.exe`** (or `KalshiAIScalper-Windows-x64.zip`) from the [Latest GitHub Release](https://github.com/childersc/kalshi-ai-scalper/releases/latest) and double-click **`KalshiAIScalper.exe`**.
3. The terminal opens automatically in safe **`PAPER` mode** (`$12.00` virtual collateral) streaming live **`KXBTCPERP`** data immediately.
4. Click **`⚡ Ask Ollama Now`** to verify your local Ollama response, or click **`▶ Start Bot`** to start automated scalping!
5. When ready for your **$12 live Perps account**, open **⚙ Settings**, add your Kalshi API Key ID + `.pem` private key (`read` + `write::trade`), click **Test Perps Auth & Sync /margin/balance**, switch mode to `LIVE` (or `DEMO`), and click **`▶ Start Bot`**.
