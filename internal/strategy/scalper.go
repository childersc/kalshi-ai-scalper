package strategy

import (
	"fmt"
	"math"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/kalshi"
)

// QuantSignal is the deterministic Perps microstructure evaluation output.
type QuantSignal struct {
	Action         string  `json:"action"` // LONG | SHORT | EXIT | HOLD
	Score          float64 `json:"score"`  // Composite signal strength [-1, +1]
	EntryStyle     string  `json:"entry_style"` // MAKER | TAKER
	TargetPrice    float64 `json:"target_price"`
	TakeProfitBps  float64 `json:"take_profit_bps"`
	StopLossBps    float64 `json:"stop_loss_bps"`
	NetEdgeBps     float64 `json:"net_edge_bps"`
	Reason         string  `json:"reason"`
	SetupTriggered bool    `json:"setup_triggered"`
}

// ActivePositionView describes an open Perps position for tick-by-tick exit monitoring.
type ActivePositionView struct {
	Ticker           string
	Side             string  // "LONG" or "SHORT"
	Qty              float64
	EntryPrice       float64
	BestFavorableBps float64 // Peak favorable move in bps (for trailing stop)
	HoldSeconds      float64
}

// ExitDecision indicates whether an open Perps position should be exited immediately.
type ExitDecision struct {
	ShouldExit    bool
	Reason        string
	ExitPrice     float64
	UseTaker      bool
	UnrealizedBps float64
}

// EvaluatePositionExit checks tick-by-tick hard TP, SL, trailing stop, and time-stop in bps.
func EvaluatePositionExit(cfg config.Config, snap MicrostructureSnapshot, pos ActivePositionView) ExitDecision {
	if pos.Qty <= 0 || pos.EntryPrice <= 0 {
		return ExitDecision{}
	}

	var exitPx float64
	var pnlBps float64
	if pos.Side == "LONG" {
		exitPx = snap.BestBid
		if exitPx <= 0 {
			exitPx = snap.MidPrice
		}
		pnlBps = math.Round(((exitPx-pos.EntryPrice)/pos.EntryPrice)*10000000) / 1000.0
	} else {
		exitPx = snap.BestAsk
		if exitPx <= 0 {
			exitPx = snap.MidPrice
		}
		pnlBps = math.Round(((pos.EntryPrice-exitPx)/pos.EntryPrice)*10000000) / 1000.0
	}

	// 1. Take-Profit hit
	if pnlBps >= cfg.TakeProfitBps {
		return ExitDecision{
			ShouldExit:    true,
			Reason:        fmt.Sprintf("Take-Profit hit (%+.1f bps >= %.1f bps)", pnlBps, cfg.TakeProfitBps),
			ExitPrice:     exitPx,
			UseTaker:      true,
			UnrealizedBps: round2(pnlBps),
		}
	}

	// 2. Hard Stop-Loss hit
	if pnlBps <= -cfg.StopLossBps {
		return ExitDecision{
			ShouldExit:    true,
			Reason:        fmt.Sprintf("Stop-Loss hit (%+.1f bps <= -%.1f bps)", pnlBps, cfg.StopLossBps),
			ExitPrice:     exitPx,
			UseTaker:      true,
			UnrealizedBps: round2(pnlBps),
		}
	}

	// 3. Trailing Stop (activates once position has gained at least TrailingStopBps + 5 bps)
	if cfg.TrailingStopBps > 0 && pos.BestFavorableBps >= cfg.TrailingStopBps+5.0 {
		drawback := pos.BestFavorableBps - pnlBps
		if drawback >= cfg.TrailingStopBps {
			return ExitDecision{
				ShouldExit:    true,
				Reason:        fmt.Sprintf("Trailing stop hit (peak %+.1f bps, now %+.1f bps)", pos.BestFavorableBps, pnlBps),
				ExitPrice:     exitPx,
				UseTaker:      true,
				UnrealizedBps: round2(pnlBps),
			}
		}
	}

	// 4. Time-Stop
	if cfg.MaxHoldSeconds > 0 && pos.HoldSeconds >= float64(cfg.MaxHoldSeconds) {
		return ExitDecision{
			ShouldExit:    true,
			Reason:        fmt.Sprintf("Time-stop reached (held %.0fs, %+.1f bps)", pos.HoldSeconds, pnlBps),
			ExitPrice:     exitPx,
			UseTaker:      true,
			UnrealizedBps: round2(pnlBps),
		}
	}

	return ExitDecision{
		ShouldExit:    false,
		ExitPrice:     exitPx,
		UnrealizedBps: round2(pnlBps),
	}
}

// EvaluateEntry computes a fee-aware Perps microstructure scalping signal.
func EvaluateEntry(cfg config.Config, mkt *kalshi.PerpMarket, snap MicrostructureSnapshot, makerFeeBps, takerFeeBps float64) QuantSignal {
	sig := QuantSignal{
		Action:        "HOLD",
		TakeProfitBps: cfg.TakeProfitBps,
		StopLossBps:   cfg.StopLossBps,
	}

	if mkt != nil && !mkt.IsTradable() {
		sig.Reason = fmt.Sprintf("Market %s is currently closed/paused (%s)", mkt.Ticker, mkt.Status)
		return sig
	}

	if snap.BestBid <= 0 || snap.BestAsk <= 0 || snap.MidPrice <= 0 {
		sig.Reason = "Waiting for two-sided Perps orderbook"
		return sig
	}

	// Gate 1: Spread filter (in bps)
	if snap.SpreadBps > cfg.MaxSpreadBps {
		sig.Reason = fmt.Sprintf("Spread %.2f bps > max %.1f bps", snap.SpreadBps, cfg.MaxSpreadBps)
		return sig
	}

	// Gate 2: Indicator warmup (fast 3-tick warmup = ~3 seconds)
	if snap.TickCount < 3 {
		sig.Reason = fmt.Sprintf("Warming up indicators (%d/3 ticks)", snap.TickCount)
		return sig
	}

	// Gate 3: Fee-adjusted expected net edge check
	entryStyle := "MAKER"
	estRTFeesBps := makerFeeBps + takerFeeBps // Maker entry + Taker exit
	if !cfg.PreferMakerOrders {
		entryStyle = "TAKER"
		estRTFeesBps = takerFeeBps * 2.0
	}
	netEdgeBps := cfg.TakeProfitBps - estRTFeesBps - snap.SpreadBps
	sig.NetEdgeBps = round2(netEdgeBps)
	if netEdgeBps < cfg.MinNetEdgeBps {
		sig.Reason = fmt.Sprintf("TP %.1f bps - fees %.1f bps - spread %.1f bps = %.1f bps < min %.1f bps",
			cfg.TakeProfitBps, estRTFeesBps, snap.SpreadBps, netEdgeBps, cfg.MinNetEdgeBps)
		return sig
	}

	// Composite Perps Microstructure Score in [-1, +1]:
	// 1. Top-5 Orderbook Imbalance (OBI): weight 0.35
	// 2. Aggressive Tape Delta: weight 0.30
	// 3. EMA Micro-Momentum (normalized by 8 bps): weight 0.20
	// 4. Perps Basis Dislocation (if perp trades below reference oracle -> bullish bounce): weight 0.10
	// 5. Mean-Reversion extreme Z-score / RSI: weight 0.05
	emaNorm := clamp(snap.EMADiffBps/8.0, -1.0, 1.0)
	basisSignal := clamp(-snap.BasisBps/10.0, -1.0, 1.0) // Discount to spot reference -> +LONG bias
	reversion := 0.0
	if snap.ZScore <= -1.7 && snap.RSI14 <= 35 {
		reversion = 0.85
	} else if snap.ZScore >= 1.7 && snap.RSI14 >= 65 {
		reversion = -0.85
	}

	score := 0.35*snap.OBI + 0.30*snap.TapeDelta + 0.20*emaNorm + 0.10*basisSignal + 0.05*reversion
	score = round4(clamp(score, -1.0, 1.0))
	sig.Score = score
	sig.EntryStyle = entryStyle

	tickStr := "0.0001"
	if mkt != nil && mkt.TickSize != "" {
		tickStr = mkt.TickSize
	}
	tick := kalshi.ParseFloat(tickStr)
	if tick <= 0 {
		tick = 0.0001
	}

	triggerThreshold := cfg.SignalThreshold
	if triggerThreshold < 0.05 {
		triggerThreshold = 0.16
	}
	if score >= triggerThreshold {
		sig.Action = "LONG"
		sig.SetupTriggered = true
		if entryStyle == "MAKER" {
			px := snap.BestBid
			if snap.BestAsk-snap.BestBid >= tick*2 {
				px = snap.BestBid + tick
			}
			sig.TargetPrice = kalshi.SnapTick(px, tickStr)
		} else {
			sig.TargetPrice = kalshi.SnapTick(snap.BestAsk, tickStr)
		}
		sig.Reason = fmt.Sprintf("Bullish LONG trigger (score %+.2f >= +%.2f | OBI %+.2f, Tape %+.2f, EMA %+.1fbps)",
			score, triggerThreshold, snap.OBI, snap.TapeDelta, snap.EMADiffBps)
		return sig
	}

	if score <= -triggerThreshold {
		sig.Action = "SHORT"
		sig.SetupTriggered = true
		if entryStyle == "MAKER" {
			px := snap.BestAsk
			if snap.BestAsk-snap.BestBid >= tick*2 {
				px = snap.BestAsk - tick
			}
			sig.TargetPrice = kalshi.SnapTick(px, tickStr)
		} else {
			sig.TargetPrice = kalshi.SnapTick(snap.BestBid, tickStr)
		}
		sig.Reason = fmt.Sprintf("Bearish SHORT trigger (score %+.2f <= -%.2f | OBI %+.2f, Tape %+.2f, EMA %+.1fbps)",
			score, triggerThreshold, snap.OBI, snap.TapeDelta, snap.EMADiffBps)
		return sig
	}

	sig.Reason = fmt.Sprintf("Waiting for |score| >= %.2f (now %+.2f | OBI %+.2f, Tape %+.2f, Basis %+.1fbps)",
		triggerThreshold, score, snap.OBI, snap.TapeDelta, snap.BasisBps)
	return sig
}

// EffectiveLeverage computes safe leverage capped by both market estimate and user's MaxLeverage.
func EffectiveLeverage(cfg config.Config, mkt *kalshi.PerpMarket) float64 {
	lev := cfg.MaxLeverage
	if lev < 1.0 {
		lev = 1.0
	}
	if mkt != nil && mkt.LeverageEstimate >= 1.0 && mkt.LeverageEstimate < lev {
		lev = mkt.LeverageEstimate
	}
	return round2(lev)
}

// ComputePerpPositionSize calculates valid contract quantity respecting $12 margin guardrails,
// leverage caps, minimum_quantity, and fractional_trading_enabled.
func ComputePerpPositionSize(cfg config.Config, mkt *kalshi.PerpMarket, availableCashUSD, currentMarginUsedUSD, contractPrice float64) (qty float64, marginRequired float64, effLev float64) {
	if contractPrice <= 0 || availableCashUSD <= 0 {
		return 0, 0, 1
	}
	effLev = EffectiveLeverage(cfg, mkt)
	remainingMarginCap := cfg.MaxTotalMarginUSD - currentMarginUsedUSD
	if remainingMarginCap <= 0 {
		return 0, 0, effLev
	}
	marginBudget := math.Min(cfg.MaxMarginPerTradeUSD, math.Min(availableCashUSD*0.92, remainingMarginCap))
	if marginBudget <= 0 {
		return 0, 0, effLev
	}

	maxNotional := marginBudget * effLev
	rawQty := maxNotional / contractPrice

	minQtyStr := "1.00"
	fractional := false
	if mkt != nil {
		minQtyStr = mkt.MinimumQuantity
		fractional = mkt.FractionalTradingEnabled
	}
	qty = kalshi.SnapQuantity(rawQty, minQtyStr, fractional)
	if qty <= 0 {
		return 0, 0, effLev
	}
	marginRequired = round4((qty * contractPrice) / effLev)
	return qty, marginRequired, effLev
}

func clamp(v, lo, hi float64) float64 {
	if v < lo {
		return lo
	}
	if v > hi {
		return hi
	}
	return v
}
