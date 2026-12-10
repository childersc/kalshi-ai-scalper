package engine

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/ledger"
)

func TestEndToEndPerpsHybridOllamaPaperScalp(t *testing.T) {
	var tickStep atomic.Int32

	// Mock Kalshi Perps (/margin/*) API server
	kalshiSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		step := int(tickStep.Load())
		bids := []string{"4.7500", "4.7510", "4.7520", "4.7535", "4.7550", "4.7560", "4.7800"}
		asks := []string{"4.7503", "4.7513", "4.7523", "4.7538", "4.7553", "4.7563", "4.7803"}
		if step >= len(bids) {
			step = len(bids) - 1
		}
		bidPx := bids[step]
		askPx := asks[step]

		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/margin/markets/KXBTCPERP":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"market": map[string]any{
					"ticker":                     "KXBTCPERP",
					"title":                      "0.0001 BTC",
					"asset_class":                "Crypto",
					"status":                     "active",
					"bid":                        bidPx,
					"ask":                        askPx,
					"price":                      bidPx,
					"tick_size":                  "0.0001",
					"minimum_quantity":           "1.00",
					"fractional_trading_enabled": false,
					"leverage_estimate":          4.5,
					"market_version":             1,
					"reference_price":            map[string]any{"price": "4.7600", "ts_ms": time.Now().UnixMilli()},
				},
			})
		case "/margin/markets/KXBTCPERP/orderbook":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"orderbook": map[string]any{
					"bids": [][]string{{bidPx, "500.00"}},
					"asks": [][]string{{askPx, "50.00"}},
				},
			})
		case "/margin/trades":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"trades": []map[string]any{
					{"trade_id": "t1", "ticker": "KXBTCPERP", "count": "80.00", "price": askPx, "taker_side": "bid"},
					{"trade_id": "t2", "ticker": "KXBTCPERP", "count": "5.00", "price": bidPx, "taker_side": "ask"},
				},
			})
		default:
			http.NotFound(w, r)
		}
	}))
	defer kalshiSrv.Close()

	// Mock local Ollama server
	ollamaSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/api/tags":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"models": []map[string]any{{"name": "llama3.2", "size": 2000000000}},
			})
		case "/api/chat":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"message": map[string]string{
					"content": `{"action":"LONG","confidence":0.85,"entry_style":"TAKER","target_price":4.7563,"take_profit_bps":35,"stop_loss_bps":22,"reasoning":"Strong bullish Perps OBI, tape delta, and discount to reference."}`,
				},
			})
		}
	}))
	defer ollamaSrv.Close()

	dir := t.TempDir()
	cfgStore, err := config.NewStore(dir)
	if err != nil {
		t.Fatal(err)
	}
	cfg := cfgStore.Get()
	cfg.Mode = config.ModePaper
	cfg.StrategyMode = config.StrategyHybridAI
	cfg.KalshiProdBaseURL = kalshiSrv.URL
	cfg.OllamaURL = ollamaSrv.URL
	cfg.OllamaModel = "llama3.2"
	cfg.ActiveTicker = "KXBTCPERP"
	cfg.PreferMakerOrders = false
	cfg.AICallIntervalSec = 2
	cfg.CooldownSeconds = 1
	cfg.TakeProfitBps = 35.0
	if err := cfgStore.Save(&cfg); err != nil {
		t.Fatal(err)
	}

	l, err := ledger.NewLedger(dir, 12.00)
	if err != nil {
		t.Fatal(err)
	}
	eng := New(cfgStore, l)
	eng.mu.Lock()
	eng.running = true
	eng.mu.Unlock()

	ctx := context.Background()
	for i := int32(0); i <= 5; i++ {
		tickStep.Store(i)
		if err := eng.PollOnce(ctx, true); err != nil {
			t.Fatalf("PollOnce step %d failed: %v", i, err)
		}
	}

	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if l.GetPosition("PAPER", "KXBTCPERP") != nil {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	pos := l.GetPosition("PAPER", "KXBTCPERP")
	if pos == nil || pos.Side != "LONG" {
		t.Fatalf("expected open LONG Perps position after Ollama confirmation, got %+v", pos)
	}

	// Advance bid to $4.7800 (+50 bps > 35 bps TP) -> instant TP exit!
	tickStep.Store(6)
	if err := eng.PollOnce(ctx, true); err != nil {
		t.Fatalf("PollOnce TP step failed: %v", err)
	}

	stats := l.Stats("PAPER", 12.00, -1, -1)
	if stats.Wins != 1 || stats.Losses != 0 || stats.RealizedNetPnLUSD <= 0 {
		t.Fatalf("expected 1 WIN with positive net P&L, got %+v", stats)
	}
}
