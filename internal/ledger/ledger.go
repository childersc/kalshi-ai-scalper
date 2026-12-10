package ledger

import (
	"bytes"
	"encoding/csv"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"sync"
	"time"
)

// ExecutionRecord logs a single filled Perps entry or exit order.
type ExecutionRecord struct {
	ID            string    `json:"id"`
	Timestamp     time.Time `json:"timestamp"`
	Mode          string    `json:"mode"` // PAPER | DEMO | LIVE
	OrderID       string    `json:"order_id"`
	ClientOrderID string    `json:"client_order_id"`
	Ticker        string    `json:"ticker"`
	Side          string    `json:"side"`     // LONG | SHORT
	BookSide      string    `json:"book_side"` // bid | ask
	Action        string    `json:"action"`   // OPEN | CLOSE
	Style         string    `json:"style"`    // MAKER | TAKER
	Qty           float64   `json:"qty"`
	Price         float64   `json:"price"` // Dollars per contract
	NotionalUSD   float64   `json:"notional_usd"`
	MarginUsedUSD float64   `json:"margin_used_usd"`
	Leverage      float64   `json:"leverage"`
	FeeUSD        float64   `json:"fee_usd"`
	AIConfidence  float64   `json:"ai_confidence"`
	AIReason      string    `json:"ai_reason"`
	TriggerReason string    `json:"trigger_reason"`
}

// OpenPosition tracks an open Perps margin position currently held by the bot.
type OpenPosition struct {
	Ticker           string    `json:"ticker"`
	Mode             string    `json:"mode"`
	Side             string    `json:"side"` // LONG | SHORT
	Qty              float64   `json:"qty"`
	EntryPrice       float64   `json:"entry_price"`
	NotionalUSD      float64   `json:"notional_usd"`
	MarginUsedUSD    float64   `json:"margin_used_usd"`
	Leverage         float64   `json:"leverage"`
	EntryFeeUSD      float64   `json:"entry_fee_usd"`
	OpenedAt         time.Time `json:"opened_at"`
	BestFavorableBps float64   `json:"best_favorable_bps"`
	CurrentMarkPrice float64   `json:"current_mark_price"`
	UnrealizedPnLUSD float64   `json:"unrealized_pnl_usd"`
	UnrealizedBps    float64   `json:"unrealized_bps"`
	AIReason         string    `json:"ai_reason"`
}

// ClosedTrade represents a completed round-trip Perps scalp with Win/Loss attribution.
type ClosedTrade struct {
	ID            string    `json:"id"`
	Mode          string    `json:"mode"`
	Ticker        string    `json:"ticker"`
	Side          string    `json:"side"` // LONG | SHORT
	Qty           float64   `json:"qty"`
	EntryPrice    float64   `json:"entry_price"`
	ExitPrice     float64   `json:"exit_price"`
	NotionalUSD   float64   `json:"notional_usd"`
	MarginUsedUSD float64   `json:"margin_used_usd"`
	EntryTime     time.Time `json:"entry_time"`
	ExitTime      time.Time `json:"exit_time"`
	HoldSeconds   float64   `json:"hold_seconds"`
	MoveBps       float64   `json:"move_bps"`
	GrossPnLUSD   float64   `json:"gross_pnl_usd"`
	TotalFeesUSD  float64   `json:"total_fees_usd"`
	NetPnLUSD     float64   `json:"net_pnl_usd"`
	Result        string    `json:"result"` // WIN | LOSS | BREAKEVEN
	EntryReason   string    `json:"entry_reason"`
	ExitReason    string    `json:"exit_reason"`
}

// EquityPoint is one point on the realized equity curve.
type EquityPoint struct {
	Timestamp time.Time `json:"ts"`
	EquityUSD float64   `json:"equity_usd"`
	NetPnLUSD float64   `json:"net_pnl_usd"`
	Result    string    `json:"result"`
}

// PerformanceStats summarizes wins, losses, fees, P&L, margin, and drawdown.
type PerformanceStats struct {
	Mode                string        `json:"mode"`
	StartingBankrollUSD float64       `json:"starting_bankroll_usd"`
	AvailableCashUSD    float64       `json:"available_cash_usd"`
	MarginUsedUSD       float64       `json:"margin_used_usd"`
	OpenNotionalUSD     float64       `json:"open_notional_usd"`
	UnrealizedPnLUSD    float64       `json:"unrealized_pnl_usd"`
	CurrentEquityUSD    float64       `json:"current_equity_usd"`
	ROIPct              float64       `json:"roi_pct"`
	TotalTrades         int           `json:"total_trades"`
	Wins                int           `json:"wins"`
	Losses              int           `json:"losses"`
	Breakevens          int           `json:"breakevens"`
	WinRatePct          float64       `json:"win_rate_pct"`
	RealizedNetPnLUSD   float64       `json:"realized_net_pnl_usd"`
	GrossProfitUSD      float64       `json:"gross_profit_usd"`
	GrossLossUSD        float64       `json:"gross_loss_usd"`
	TotalFeesUSD        float64       `json:"total_fees_usd"`
	ProfitFactor        float64       `json:"profit_factor"`
	AvgWinUSD           float64       `json:"avg_win_usd"`
	AvgLossUSD          float64       `json:"avg_loss_usd"`
	ExpectancyUSD       float64       `json:"expectancy_usd"`
	BestTradeUSD        float64       `json:"best_trade_usd"`
	WorstTradeUSD       float64       `json:"worst_trade_usd"`
	MaxDrawdownUSD      float64       `json:"max_drawdown_usd"`
	DailyNetPnLUSD      float64       `json:"daily_net_pnl_usd"`
	ConsecutiveLosses   int           `json:"consecutive_losses"`
	CurrentStreak       int           `json:"current_streak"`
	EquityCurve         []EquityPoint `json:"equity_curve"`
}

type persistedState struct {
	StartingBankrollUSD float64                  `json:"starting_bankroll_usd"`
	PaperCashUSD        float64                  `json:"paper_cash_usd"`
	Positions           map[string]*OpenPosition `json:"positions"`
	Executions          []ExecutionRecord        `json:"executions"`
	ClosedTrades        []ClosedTrade            `json:"closed_trades"`
	Seq                 int64                    `json:"seq"`
}

// Ledger manages persistent Perps executions, margin positions, and Win/Loss analytics.
type Ledger struct {
	mu    sync.RWMutex
	path  string
	state persistedState
}

// NewLedger loads or initializes the trade ledger at dataDir/perps_ledger.json.
func NewLedger(dataDir string, startingBankrollUSD float64) (*Ledger, error) {
	if err := os.MkdirAll(dataDir, 0o755); err != nil {
		return nil, err
	}
	if startingBankrollUSD <= 0 {
		startingBankrollUSD = 12.0
	}
	path := filepath.Join(dataDir, "perps_ledger.json")
	l := &Ledger{
		path: path,
		state: persistedState{
			StartingBankrollUSD: startingBankrollUSD,
			PaperCashUSD:        startingBankrollUSD,
			Positions:           make(map[string]*OpenPosition),
		},
	}
	if data, err := os.ReadFile(path); err == nil {
		var loaded persistedState
		if err := json.Unmarshal(data, &loaded); err == nil {
			if loaded.Positions == nil {
				loaded.Positions = make(map[string]*OpenPosition)
			}
			if loaded.StartingBankrollUSD <= 0 {
				loaded.StartingBankrollUSD = startingBankrollUSD
			}
			l.state = loaded
		}
	}
	return l, nil
}

func (l *Ledger) saveLocked() error {
	data, err := json.MarshalIndent(l.state, "", "  ")
	if err != nil {
		return err
	}
	tmp := l.path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, l.path)
}

func (l *Ledger) nextIDLocked(prefix string) string {
	l.state.Seq++
	return fmt.Sprintf("%s-%d", prefix, l.state.Seq)
}

// RecordOpen logs a Perps entry fill and locks paper margin + entry fee.
func (l *Ledger) RecordOpen(rec ExecutionRecord) (*OpenPosition, error) {
	l.mu.Lock()
	defer l.mu.Unlock()

	if rec.Timestamp.IsZero() {
		rec.Timestamp = time.Now().UTC()
	}
	if rec.ID == "" {
		rec.ID = l.nextIDLocked("EX")
	}
	rec.Action = "OPEN"
	if rec.Leverage < 1.0 {
		rec.Leverage = 1.0
	}
	rec.NotionalUSD = round6(rec.Price * rec.Qty)
	if rec.MarginUsedUSD <= 0 {
		rec.MarginUsedUSD = round6(rec.NotionalUSD / rec.Leverage)
	}

	if rec.Mode == "PAPER" {
		l.state.PaperCashUSD = round6(l.state.PaperCashUSD - rec.MarginUsedUSD - rec.FeeUSD)
	}

	key := posKey(rec.Mode, rec.Ticker)
	existing, ok := l.state.Positions[key]
	if !ok || existing.Side != rec.Side {
		existing = &OpenPosition{
			Ticker:           rec.Ticker,
			Mode:             rec.Mode,
			Side:             rec.Side,
			Qty:              rec.Qty,
			EntryPrice:       round6(rec.Price),
			NotionalUSD:      rec.NotionalUSD,
			MarginUsedUSD:    rec.MarginUsedUSD,
			Leverage:         rec.Leverage,
			EntryFeeUSD:      round6(rec.FeeUSD),
			OpenedAt:         rec.Timestamp,
			CurrentMarkPrice: round6(rec.Price),
			AIReason:         rec.AIReason,
		}
		l.state.Positions[key] = existing
	} else {
		totalQty := existing.Qty + rec.Qty
		existing.EntryPrice = round6((existing.EntryPrice*existing.Qty + rec.Price*rec.Qty) / totalQty)
		existing.Qty = round4(totalQty)
		existing.NotionalUSD = round6(existing.EntryPrice * existing.Qty)
		existing.MarginUsedUSD = round6(existing.MarginUsedUSD + rec.MarginUsedUSD)
		existing.EntryFeeUSD = round6(existing.EntryFeeUSD + rec.FeeUSD)
	}

	l.state.Executions = append(l.state.Executions, rec)
	if len(l.state.Executions) > 2000 {
		l.state.Executions = l.state.Executions[len(l.state.Executions)-2000:]
	}
	cp := *existing
	return &cp, l.saveLocked()
}

// RecordClose logs a Perps exit fill, releases margin, and records a ClosedTrade (WIN/LOSS).
func (l *Ledger) RecordClose(rec ExecutionRecord) (*ClosedTrade, error) {
	l.mu.Lock()
	defer l.mu.Unlock()

	if rec.Timestamp.IsZero() {
		rec.Timestamp = time.Now().UTC()
	}
	if rec.ID == "" {
		rec.ID = l.nextIDLocked("EX")
	}
	rec.Action = "CLOSE"

	key := posKey(rec.Mode, rec.Ticker)
	pos, ok := l.state.Positions[key]
	if !ok || pos.Qty <= 0 {
		return nil, fmt.Errorf("no open %s position for %s", rec.Mode, rec.Ticker)
	}

	closeQty := math.Min(rec.Qty, pos.Qty)
	if closeQty <= 0 {
		closeQty = pos.Qty
	}
	ratio := closeQty / pos.Qty
	rec.Qty = closeQty
	rec.Side = pos.Side
	rec.NotionalUSD = round6(rec.Price * closeQty)
	releasedMargin := round6(pos.MarginUsedUSD * ratio)
	entryFeePortion := round6(pos.EntryFeeUSD * ratio)
	totalFees := round6(entryFeePortion + rec.FeeUSD)

	var grossPnL float64
	var moveBps float64
	if pos.Side == "LONG" {
		grossPnL = round6((rec.Price - pos.EntryPrice) * closeQty)
		if pos.EntryPrice > 0 {
			moveBps = round2(((rec.Price - pos.EntryPrice) / pos.EntryPrice) * 10000.0)
		}
	} else {
		grossPnL = round6((pos.EntryPrice - rec.Price) * closeQty)
		if pos.EntryPrice > 0 {
			moveBps = round2(((pos.EntryPrice - rec.Price) / pos.EntryPrice) * 10000.0)
		}
	}
	netPnL := round6(grossPnL - totalFees)

	if rec.Mode == "PAPER" {
		// Entry fee was already deducted on open; return margin + grossPnL - exitFee
		l.state.PaperCashUSD = round6(l.state.PaperCashUSD + releasedMargin + grossPnL - rec.FeeUSD)
	}

	result := "BREAKEVEN"
	if netPnL > 0.00001 {
		result = "WIN"
	} else if netPnL < -0.00001 {
		result = "LOSS"
	}

	closed := ClosedTrade{
		ID:            l.nextIDLocked("TR"),
		Mode:          rec.Mode,
		Ticker:        rec.Ticker,
		Side:          pos.Side,
		Qty:           closeQty,
		EntryPrice:    pos.EntryPrice,
		ExitPrice:     round6(rec.Price),
		NotionalUSD:   round6(pos.EntryPrice * closeQty),
		MarginUsedUSD: releasedMargin,
		EntryTime:     pos.OpenedAt,
		ExitTime:      rec.Timestamp,
		HoldSeconds:   round2(rec.Timestamp.Sub(pos.OpenedAt).Seconds()),
		MoveBps:       moveBps,
		GrossPnLUSD:   grossPnL,
		TotalFeesUSD:  totalFees,
		NetPnLUSD:     netPnL,
		Result:        result,
		EntryReason:   pos.AIReason,
		ExitReason:    rec.TriggerReason,
	}

	pos.Qty = round4(pos.Qty - closeQty)
	pos.MarginUsedUSD = round6(pos.MarginUsedUSD - releasedMargin)
	pos.EntryFeeUSD = round6(pos.EntryFeeUSD - entryFeePortion)
	pos.NotionalUSD = round6(pos.EntryPrice * pos.Qty)
	if pos.Qty <= 0.0001 {
		delete(l.state.Positions, key)
	}

	l.state.Executions = append(l.state.Executions, rec)
	l.state.ClosedTrades = append(l.state.ClosedTrades, closed)
	if len(l.state.ClosedTrades) > 2000 {
		l.state.ClosedTrades = l.state.ClosedTrades[len(l.state.ClosedTrades)-2000:]
	}
	return &closed, l.saveLocked()
}

// UpdateMark updates mark-to-market unrealized P&L and peak favorable bps excursion.
func (l *Ledger) UpdateMark(mode, ticker string, bestBid, bestAsk, mid float64) *OpenPosition {
	l.mu.Lock()
	defer l.mu.Unlock()
	key := posKey(mode, ticker)
	pos, ok := l.state.Positions[key]
	if !ok {
		return nil
	}
	var markPx float64
	var grossPnL float64
	var bps float64
	if pos.Side == "LONG" {
		markPx = bestBid
		if markPx <= 0 {
			markPx = mid
		}
		grossPnL = (markPx - pos.EntryPrice) * pos.Qty
		if pos.EntryPrice > 0 {
			bps = ((markPx - pos.EntryPrice) / pos.EntryPrice) * 10000.0
		}
	} else {
		markPx = bestAsk
		if markPx <= 0 {
			markPx = mid
		}
		grossPnL = (pos.EntryPrice - markPx) * pos.Qty
		if pos.EntryPrice > 0 {
			bps = ((pos.EntryPrice - markPx) / pos.EntryPrice) * 10000.0
		}
	}
	pos.CurrentMarkPrice = round6(markPx)
	pos.UnrealizedBps = round2(bps)
	pos.UnrealizedPnLUSD = round6(grossPnL - pos.EntryFeeUSD)
	if bps > pos.BestFavorableBps {
		pos.BestFavorableBps = round2(bps)
	}
	cp := *pos
	return &cp
}

// GetPosition returns a copy of the open position for mode+ticker, or nil if flat.
func (l *Ledger) GetPosition(mode, ticker string) *OpenPosition {
	l.mu.RLock()
	defer l.mu.RUnlock()
	pos, ok := l.state.Positions[posKey(mode, ticker)]
	if !ok {
		return nil
	}
	cp := *pos
	return &cp
}

// OpenPositions returns all open positions for the given mode (or all if mode == "").
func (l *Ledger) OpenPositions(mode string) []OpenPosition {
	l.mu.RLock()
	defer l.mu.RUnlock()
	out := make([]OpenPosition, 0, len(l.state.Positions))
	for _, p := range l.state.Positions {
		if mode == "" || p.Mode == mode {
			out = append(out, *p)
		}
	}
	return out
}

// RecentExecutions returns the newest N execution records (reverse chronological).
func (l *Ledger) RecentExecutions(mode string, limit int) []ExecutionRecord {
	l.mu.RLock()
	defer l.mu.RUnlock()
	if limit <= 0 {
		limit = 100
	}
	out := make([]ExecutionRecord, 0, limit)
	for i := len(l.state.Executions) - 1; i >= 0 && len(out) < limit; i-- {
		ex := l.state.Executions[i]
		if mode == "" || ex.Mode == mode {
			out = append(out, ex)
		}
	}
	return out
}

// RecentClosedTrades returns the newest N closed trades (reverse chronological).
func (l *Ledger) RecentClosedTrades(mode string, limit int) []ClosedTrade {
	l.mu.RLock()
	defer l.mu.RUnlock()
	if limit <= 0 {
		limit = 200
	}
	out := make([]ClosedTrade, 0, limit)
	for i := len(l.state.ClosedTrades) - 1; i >= 0 && len(out) < limit; i-- {
		tr := l.state.ClosedTrades[i]
		if mode == "" || tr.Mode == mode {
			out = append(out, tr)
		}
	}
	return out
}

// Stats computes complete Win/Loss and P&L performance metrics for a given mode.
func (l *Ledger) Stats(mode string, startingBankrollUSD, liveCashOverride, liveEquityOverride float64) PerformanceStats {
	l.mu.RLock()
	defer l.mu.RUnlock()

	if startingBankrollUSD <= 0 {
		startingBankrollUSD = l.state.StartingBankrollUSD
	}
	if startingBankrollUSD <= 0 {
		startingBankrollUSD = 12.0
	}

	st := PerformanceStats{
		Mode:                mode,
		StartingBankrollUSD: round2(startingBankrollUSD),
	}

	todayUTC := time.Now().UTC().Format("2006-01-02")
	runningEq := startingBankrollUSD
	peakEq := startingBankrollUSD
	maxDD := 0.0

	st.EquityCurve = append(st.EquityCurve, EquityPoint{
		Timestamp: time.Now().UTC(),
		EquityUSD: round4(runningEq),
		NetPnLUSD: 0,
		Result:    "START",
	})

	var winSum, lossSum float64
	consecLosses := 0
	streak := 0

	for _, tr := range l.state.ClosedTrades {
		if mode != "" && tr.Mode != mode {
			continue
		}
		st.TotalTrades++
		st.RealizedNetPnLUSD += tr.NetPnLUSD
		st.TotalFeesUSD += tr.TotalFeesUSD
		if tr.ExitTime.UTC().Format("2006-01-02") == todayUTC {
			st.DailyNetPnLUSD += tr.NetPnLUSD
		}
		if tr.NetPnLUSD > st.BestTradeUSD || st.TotalTrades == 1 {
			st.BestTradeUSD = tr.NetPnLUSD
		}
		if tr.NetPnLUSD < st.WorstTradeUSD || st.TotalTrades == 1 {
			st.WorstTradeUSD = tr.NetPnLUSD
		}

		switch tr.Result {
		case "WIN":
			st.Wins++
			winSum += tr.NetPnLUSD
			consecLosses = 0
			if streak >= 0 {
				streak++
			} else {
				streak = 1
			}
		case "LOSS":
			st.Losses++
			lossSum += math.Abs(tr.NetPnLUSD)
			consecLosses++
			if streak <= 0 {
				streak--
			} else {
				streak = -1
			}
		default:
			st.Breakevens++
		}

		runningEq += tr.NetPnLUSD
		if runningEq > peakEq {
			peakEq = runningEq
		}
		dd := peakEq - runningEq
		if dd > maxDD {
			maxDD = dd
		}
		st.EquityCurve = append(st.EquityCurve, EquityPoint{
			Timestamp: tr.ExitTime,
			EquityUSD: round4(runningEq),
			NetPnLUSD: round4(tr.NetPnLUSD),
			Result:    tr.Result,
		})
	}

	for _, p := range l.state.Positions {
		if mode != "" && p.Mode != mode {
			continue
		}
		st.MarginUsedUSD += p.MarginUsedUSD
		st.OpenNotionalUSD += p.NotionalUSD
		st.UnrealizedPnLUSD += p.UnrealizedPnLUSD
	}

	st.GrossProfitUSD = round4(winSum)
	st.GrossLossUSD = round4(lossSum)
	st.RealizedNetPnLUSD = round4(st.RealizedNetPnLUSD)
	st.TotalFeesUSD = round4(st.TotalFeesUSD)
	st.DailyNetPnLUSD = round4(st.DailyNetPnLUSD)
	st.MarginUsedUSD = round4(st.MarginUsedUSD)
	st.OpenNotionalUSD = round4(st.OpenNotionalUSD)
	st.UnrealizedPnLUSD = round4(st.UnrealizedPnLUSD)
	st.BestTradeUSD = round4(st.BestTradeUSD)
	st.WorstTradeUSD = round4(st.WorstTradeUSD)
	st.MaxDrawdownUSD = round4(maxDD)
	st.ConsecutiveLosses = consecLosses
	st.CurrentStreak = streak

	if st.TotalTrades > 0 {
		st.WinRatePct = round2(float64(st.Wins) / float64(st.TotalTrades) * 100.0)
		st.ExpectancyUSD = round4(st.RealizedNetPnLUSD / float64(st.TotalTrades))
	}
	if st.Wins > 0 {
		st.AvgWinUSD = round4(winSum / float64(st.Wins))
	}
	if st.Losses > 0 {
		st.AvgLossUSD = round4(lossSum / float64(st.Losses))
	}
	if lossSum > 0 {
		st.ProfitFactor = round2(winSum / lossSum)
	} else if winSum > 0 {
		st.ProfitFactor = 99.99
	}

	if mode == "PAPER" || liveCashOverride < 0 {
		st.AvailableCashUSD = round4(l.state.PaperCashUSD)
		st.CurrentEquityUSD = round4(st.AvailableCashUSD + st.MarginUsedUSD + st.UnrealizedPnLUSD)
	} else {
		st.AvailableCashUSD = round4(liveCashOverride)
		if liveEquityOverride > 0 {
			st.CurrentEquityUSD = round4(liveEquityOverride)
		} else {
			st.CurrentEquityUSD = round4(liveCashOverride + st.MarginUsedUSD + st.UnrealizedPnLUSD)
		}
	}

	if st.StartingBankrollUSD > 0 {
		st.ROIPct = round2(((st.CurrentEquityUSD - st.StartingBankrollUSD) / st.StartingBankrollUSD) * 100.0)
	}
	return st
}

// ResetPaper resets paper cash, positions, executions, and closed trades to startingBankrollUSD.
func (l *Ledger) ResetPaper(startingBankrollUSD float64) error {
	l.mu.Lock()
	defer l.mu.Unlock()
	if startingBankrollUSD <= 0 {
		startingBankrollUSD = 12.0
	}
	l.state.StartingBankrollUSD = startingBankrollUSD
	l.state.PaperCashUSD = startingBankrollUSD
	for k, p := range l.state.Positions {
		if p.Mode == "PAPER" {
			delete(l.state.Positions, k)
		}
	}
	keptExec := l.state.Executions[:0]
	for _, ex := range l.state.Executions {
		if ex.Mode != "PAPER" {
			keptExec = append(keptExec, ex)
		}
	}
	l.state.Executions = keptExec

	keptClosed := l.state.ClosedTrades[:0]
	for _, tr := range l.state.ClosedTrades {
		if tr.Mode != "PAPER" {
			keptClosed = append(keptClosed, tr)
		}
	}
	l.state.ClosedTrades = keptClosed
	return l.saveLocked()
}

// ExportClosedTradesCSV returns closed round-trip Perps trades as CSV bytes.
func (l *Ledger) ExportClosedTradesCSV(mode string) ([]byte, error) {
	l.mu.RLock()
	defer l.mu.RUnlock()

	var buf bytes.Buffer
	w := csv.NewWriter(&buf)
	_ = w.Write([]string{
		"TradeID", "Mode", "Ticker", "Side", "Qty",
		"EntryPrice", "ExitPrice", "NotionalUSD", "MarginUsedUSD",
		"EntryTime", "ExitTime", "HoldSeconds", "MoveBps",
		"GrossPnLUSD", "TotalFeesUSD", "NetPnLUSD", "Result", "EntryReason", "ExitReason",
	})
	for _, tr := range l.state.ClosedTrades {
		if mode != "" && tr.Mode != mode {
			continue
		}
		_ = w.Write([]string{
			tr.ID, tr.Mode, tr.Ticker, tr.Side, fmt.Sprintf("%.2f", tr.Qty),
			fmt.Sprintf("%.4f", tr.EntryPrice), fmt.Sprintf("%.4f", tr.ExitPrice),
			fmt.Sprintf("%.4f", tr.NotionalUSD), fmt.Sprintf("%.4f", tr.MarginUsedUSD),
			tr.EntryTime.Format(time.RFC3339), tr.ExitTime.Format(time.RFC3339),
			fmt.Sprintf("%.1f", tr.HoldSeconds), fmt.Sprintf("%.2f", tr.MoveBps),
			fmt.Sprintf("%.6f", tr.GrossPnLUSD), fmt.Sprintf("%.6f", tr.TotalFeesUSD), fmt.Sprintf("%.6f", tr.NetPnLUSD),
			tr.Result, tr.EntryReason, tr.ExitReason,
		})
	}
	w.Flush()
	return buf.Bytes(), w.Error()
}

func posKey(mode, ticker string) string { return mode + "|" + ticker }
func round2(v float64) float64          { return math.Round(v*100) / 100 }
func round4(v float64) float64          { return math.Round(v*10000) / 10000 }
func round6(v float64) float64          { return math.Round(v*1000000) / 1000000 }
