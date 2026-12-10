package ledger

import (
	"math"
	"testing"
	"time"
)

func TestPerpsWinLossLedgerAndPersistence(t *testing.T) {
	dir := t.TempDir()
	l, err := NewLedger(dir, 12.00)
	if err != nil {
		t.Fatalf("NewLedger failed: %v", err)
	}

	// Trade 1: WIN on LONG (2 contracts @ $5.00 -> exit @ $5.05 => gross +$0.10, fees $0.014, net +$0.086)
	_, err = l.RecordOpen(ExecutionRecord{
		Mode: "PAPER", Ticker: "KXBTCPERP", Side: "LONG", Style: "MAKER",
		Qty: 2, Price: 5.00, Leverage: 3.0, FeeUSD: 0.002, Timestamp: time.Now().UTC(),
	})
	if err != nil {
		t.Fatal(err)
	}
	tr1, err := l.RecordClose(ExecutionRecord{
		Mode: "PAPER", Ticker: "KXBTCPERP", Side: "LONG", Style: "TAKER",
		Qty: 2, Price: 5.05, FeeUSD: 0.012, TriggerReason: "Take-Profit",
		Timestamp: time.Now().UTC().Add(15 * time.Second),
	})
	if err != nil {
		t.Fatal(err)
	}
	if tr1.Result != "WIN" || math.Abs(tr1.NetPnLUSD-0.086) > 1e-4 {
		t.Fatalf("unexpected tr1: %+v", tr1)
	}

	// Trade 2: LOSS on SHORT (2 contracts @ $5.00 -> exit @ $5.03 => gross -$0.06, fees $0.024, net -$0.084)
	_, err = l.RecordOpen(ExecutionRecord{
		Mode: "PAPER", Ticker: "KXBTCPERP", Side: "SHORT", Style: "TAKER",
		Qty: 2, Price: 5.00, Leverage: 3.0, FeeUSD: 0.012, Timestamp: time.Now().UTC(),
	})
	if err != nil {
		t.Fatal(err)
	}
	tr2, err := l.RecordClose(ExecutionRecord{
		Mode: "PAPER", Ticker: "KXBTCPERP", Side: "SHORT", Style: "TAKER",
		Qty: 2, Price: 5.03, FeeUSD: 0.012, TriggerReason: "Stop-Loss",
		Timestamp: time.Now().UTC().Add(20 * time.Second),
	})
	if err != nil {
		t.Fatal(err)
	}
	if tr2.Result != "LOSS" || math.Abs(tr2.NetPnLUSD-(-0.084)) > 1e-4 {
		t.Fatalf("unexpected tr2: %+v", tr2)
	}

	stats := l.Stats("PAPER", 12.00, -1, -1)
	if stats.Wins != 1 || stats.Losses != 1 || stats.WinRatePct != 50.0 {
		t.Fatalf("unexpected win/loss stats: %+v", stats)
	}
	if math.Abs(stats.RealizedNetPnLUSD-0.002) > 1e-4 {
		t.Fatalf("expected realized net +$0.002, got $%.6f", stats.RealizedNetPnLUSD)
	}
	if math.Abs(stats.AvailableCashUSD-12.002) > 1e-4 {
		t.Fatalf("expected paper cash $12.002, got $%.6f", stats.AvailableCashUSD)
	}

	reloaded, err := NewLedger(dir, 12.00)
	if err != nil {
		t.Fatal(err)
	}
	rStats := reloaded.Stats("PAPER", 12.00, -1, -1)
	if rStats.TotalTrades != 2 || rStats.Wins != 1 || rStats.Losses != 1 {
		t.Fatalf("reloaded ledger mismatch: %+v", rStats)
	}
}
