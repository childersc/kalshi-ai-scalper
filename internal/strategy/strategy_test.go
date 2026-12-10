package strategy

import (
	"testing"
	"time"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/kalshi"
)

func TestPerpsMicrostructureAndScalpTriggers(t *testing.T) {
	cfg := *config.DefaultConfig("/tmp")
	tracker := NewIndicatorTracker(100)
	mkt := &kalshi.PerpMarket{
		Ticker:                   "KXBTCPERP",
		Title:                    "0.0001 BTC",
		Status:                   "active",
		TickSize:                 "0.0001",
		MinimumQuantity:          "1.00",
		FractionalTradingEnabled: false,
		LeverageEstimate:         4.5,
		ReferencePrice:           &kalshi.TimestampedPrice{Price: "4.7600"},
	}

	trades := []kalshi.PerpTrade{
		{Count: "50.00", TakerSide: "bid", Price: "4.7560"},
		{Count: "40.00", TakerSide: "bid", Price: "4.7555"},
		{Count: "5.00", TakerSide: "ask", Price: "4.7550"},
	}

	var snap MicrostructureSnapshot
	prices := []float64{4.7500, 4.7510, 4.7520, 4.7535, 4.7550, 4.7560}
	for _, p := range prices {
		ob := &kalshi.Orderbook{
			Ticker:    mkt.Ticker,
			Bids:      []kalshi.BookLevel{{Price: p, Qty: 500}, {Price: p - 0.0005, Qty: 400}},
			Asks:      []kalshi.BookLevel{{Price: p + 0.0003, Qty: 40}, {Price: p + 0.0008, Qty: 50}},
			BestBid:   p,
			BestAsk:   p + 0.0003,
			MidPrice:  p + 0.00015,
			Spread:    0.0003,
			SpreadBps: (0.0003 / p) * 10000,
			FetchedAt: time.Now().UTC(),
		}
		snap = tracker.Update(mkt, ob, trades, 2.0, 12.0)
	}

	sig := EvaluateEntry(cfg, mkt, snap, 2.0, 12.0)
	if !sig.SetupTriggered || sig.Action != "LONG" {
		t.Fatalf("expected LONG setup trigger, got %+v", sig)
	}

	// Verify $12 bankroll Perps sizing: $4 max margin * 3x leverage = $12 notional -> 2 contracts @ $4.756 = $9.512 notional
	qty, marginReq, effLev := ComputePerpPositionSize(cfg, mkt, 12.00, 0, 4.7560)
	if qty != 2.0 || effLev != 3.0 || marginReq <= 0 {
		t.Fatalf("expected 2 contracts @ 3x lev, got qty=%.2f margin=%.4f lev=%.2f", qty, marginReq, effLev)
	}

	// Verify Take-Profit (+35 bps) exit fires immediately: 4.7560 * 1.0036 = 4.7731
	exit := EvaluatePositionExit(cfg, MicrostructureSnapshot{
		BestBid:  4.7731,
		BestAsk:  4.7734,
		MidPrice: 4.77325,
	}, ActivePositionView{
		Ticker:      mkt.Ticker,
		Side:        "LONG",
		Qty:         2,
		EntryPrice:  4.7560,
		HoldSeconds: 20,
	})
	if !exit.ShouldExit {
		t.Fatalf("expected Take-Profit exit at +35 bps, got %+v", exit)
	}

	// Verify Stop-Loss (-22 bps) exit fires immediately: 4.7560 * 0.9977 = 4.7450
	slExit := EvaluatePositionExit(cfg, MicrostructureSnapshot{
		BestBid:  4.7450,
		BestAsk:  4.7453,
		MidPrice: 4.74515,
	}, ActivePositionView{
		Ticker:      mkt.Ticker,
		Side:        "LONG",
		Qty:         2,
		EntryPrice:  4.7560,
		HoldSeconds: 15,
	})
	if !slExit.ShouldExit {
		t.Fatalf("expected Stop-Loss exit at -22 bps, got %+v", slExit)
	}
}
