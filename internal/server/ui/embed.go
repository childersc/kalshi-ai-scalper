package ui

import "embed"

// Files holds the embedded trading terminal web assets (including TradingView Lightweight Charts)
// compiled directly into KalshiAIScalper.exe.
//
//go:embed index.html styles.css app.js lightweight-charts.js
var Files embed.FS
