package strategy

import (
	"fmt"
	"math"
	"strings"
	"time"

	"kalshi-ai-scalper/internal/kalshi"
)

// PriceTick stores a single timestamped Perps bid/ask/mid observation.
type PriceTick struct {
	Timestamp time.Time `json:"ts"`
	BestBid   float64   `json:"bid"`
	BestAsk   float64   `json:"ask"`
	Mid       float64   `json:"mid"`
	SpreadBps float64   `json:"spread_bps"`
	OBI       float64   `json:"obi"`
}

// MicrostructureSnapshot contains all live quantitative features for a Perps tick.
type MicrostructureSnapshot struct {
	Ticker         string    `json:"ticker"`
	Timestamp      time.Time `json:"timestamp"`
	BestBid        float64   `json:"best_bid"`
	BestAsk        float64   `json:"best_ask"`
	MidPrice       float64   `json:"mid_price"`
	ReferencePrice float64   `json:"reference_price"`
	BasisBps       float64   `json:"basis_bps"`      // (Mid - Ref) / Ref * 10000
	SpreadBps      float64   `json:"spread_bps"`     // (Ask - Bid) / Mid * 10000
	OBI            float64   `json:"obi"`            // Top-5 Orderbook Imbalance [-1, +1]
	TapeDelta      float64   `json:"tape_delta"`     // Recent aggressive buy vs sell flow [-1, +1]
	EMAFast        float64   `json:"ema_fast"`       // 5-tick EMA
	EMASlow        float64   `json:"ema_slow"`       // 15-tick EMA
	EMADiffBps     float64   `json:"ema_diff_bps"`   // (EMAFast - EMASlow) / EMASlow * 10000
	RSI14          float64   `json:"rsi_14"`         // 14-tick RSI [0, 100]
	ZScore         float64   `json:"z_score"`        // 20-tick Bollinger z-score
	VolatilityBps  float64   `json:"volatility_bps"` // 20-tick std dev in bps
	MakerRTFeeBps  float64   `json:"maker_rt_fee_bps"`
	TakerRTFeeBps  float64   `json:"taker_rt_fee_bps"`
	TickCount      int       `json:"tick_count"`
}

// IndicatorTracker maintains rolling microstructure state for the active Perps ticker.
type IndicatorTracker struct {
	ticker   string
	ticks    []PriceTick
	maxTicks int
	emaFast  float64
	emaSlow  float64
	emaInit  bool
}

// NewIndicatorTracker creates a rolling indicator tracker.
func NewIndicatorTracker(maxTicks int) *IndicatorTracker {
	if maxTicks < 60 {
		maxTicks = 200
	}
	return &IndicatorTracker{maxTicks: maxTicks}
}

// Reset clears state when switching Perps instruments.
func (t *IndicatorTracker) Reset(ticker string) {
	t.ticker = ticker
	t.ticks = nil
	t.emaFast = 0
	t.emaSlow = 0
	t.emaInit = false
}

// Ticks returns a copy of the rolling price history for charting.
func (t *IndicatorTracker) Ticks() []PriceTick {
	out := make([]PriceTick, len(t.ticks))
	copy(out, t.ticks)
	return out
}

// Update ingests the latest Perps market, orderbook, and public trades, returning computed features.
func (t *IndicatorTracker) Update(mkt *kalshi.PerpMarket, ob *kalshi.Orderbook, trades []kalshi.PerpTrade, makerFeeBps, takerFeeBps float64) MicrostructureSnapshot {
	if ob.Ticker != t.ticker {
		t.Reset(ob.Ticker)
	}

	now := ob.FetchedAt
	if now.IsZero() {
		now = time.Now().UTC()
	}

	obi := computeOBI(ob, 5)
	tapeDelta := computeTapeDelta(trades, 25)

	tick := PriceTick{
		Timestamp: now,
		BestBid:   ob.BestBid,
		BestAsk:   ob.BestAsk,
		Mid:       ob.MidPrice,
		SpreadBps: ob.SpreadBps,
		OBI:       obi,
	}

	if tick.Mid > 0 {
		t.ticks = append(t.ticks, tick)
		if len(t.ticks) > t.maxTicks {
			t.ticks = t.ticks[len(t.ticks)-t.maxTicks:]
		}
		if !t.emaInit {
			t.emaFast = tick.Mid
			t.emaSlow = tick.Mid
			t.emaInit = true
		} else {
			alphaFast := 2.0 / (5.0 + 1.0)
			alphaSlow := 2.0 / (15.0 + 1.0)
			t.emaFast = alphaFast*tick.Mid + (1-alphaFast)*t.emaFast
			t.emaSlow = alphaSlow*tick.Mid + (1-alphaSlow)*t.emaSlow
		}
	}

	rsi := computeRSI(t.ticks, 14)
	zScore, volBps := computeZScoreAndVolBps(t.ticks, 20)

	mid := ob.MidPrice
	if mid <= 0 && mkt != nil {
		mid = kalshi.ParseFloat(mkt.Price)
	}

	var refPx, basisBps float64
	if mkt != nil && mkt.ReferencePrice != nil {
		refPx = kalshi.ParseFloat(mkt.ReferencePrice.Price)
		if refPx > 0 && mid > 0 {
			basisBps = ((mid - refPx) / refPx) * 10000.0
		}
	}

	var emaDiffBps float64
	if t.emaSlow > 0 {
		emaDiffBps = ((t.emaFast - t.emaSlow) / t.emaSlow) * 10000.0
	}

	return MicrostructureSnapshot{
		Ticker:         ob.Ticker,
		Timestamp:      now,
		BestBid:        ob.BestBid,
		BestAsk:        ob.BestAsk,
		MidPrice:       mid,
		ReferencePrice: refPx,
		BasisBps:       round2(basisBps),
		SpreadBps:      round2(ob.SpreadBps),
		OBI:            round4(obi),
		TapeDelta:      round4(tapeDelta),
		EMAFast:        round6(t.emaFast),
		EMASlow:        round6(t.emaSlow),
		EMADiffBps:     round2(emaDiffBps),
		RSI14:          round2(rsi),
		ZScore:         round2(zScore),
		VolatilityBps:  round2(volBps),
		MakerRTFeeBps:  round2(makerFeeBps * 2.0),
		TakerRTFeeBps:  round2(takerFeeBps * 2.0),
		TickCount:      len(t.ticks),
	}
}

// FormatBookSummary renders top N orderbook levels compactly for LLM prompts.
func FormatBookSummary(levels []kalshi.BookLevel, maxN int) string {
	if len(levels) == 0 {
		return "empty"
	}
	if len(levels) > maxN {
		levels = levels[:maxN]
	}
	parts := make([]string, 0, len(levels))
	for _, l := range levels {
		parts = append(parts, fmt.Sprintf("$%.4f(%.0f)", l.Price, l.Qty))
	}
	return strings.Join(parts, ", ")
}

// FormatTapeSummary renders recent Perps public trades compactly for LLM prompts.
func FormatTapeSummary(trades []kalshi.PerpTrade, maxN int) string {
	if len(trades) == 0 {
		return "none"
	}
	if len(trades) > maxN {
		trades = trades[:maxN]
	}
	parts := make([]string, 0, len(trades))
	for _, tr := range trades {
		side := "BUY"
		if strings.EqualFold(tr.TakerSide, "ask") {
			side = "SELL"
		}
		parts = append(parts, fmt.Sprintf("%s@%s(x%s)", side, tr.Price, tr.Count))
	}
	return strings.Join(parts, ", ")
}

func computeOBI(ob *kalshi.Orderbook, depth int) float64 {
	var bidVol, askVol float64
	for i := 0; i < len(ob.Bids) && i < depth; i++ {
		weight := 1.0 / float64(i+1)
		bidVol += ob.Bids[i].Qty * weight
	}
	for i := 0; i < len(ob.Asks) && i < depth; i++ {
		weight := 1.0 / float64(i+1)
		askVol += ob.Asks[i].Qty * weight
	}
	total := bidVol + askVol
	if total <= 0 {
		return 0
	}
	return (bidVol - askVol) / total
}

func computeTapeDelta(trades []kalshi.PerpTrade, maxN int) float64 {
	if len(trades) == 0 {
		return 0
	}
	var buyVol, sellVol float64
	for i := 0; i < len(trades) && i < maxN; i++ {
		qty := kalshi.ParseFloat(trades[i].Count)
		if qty <= 0 {
			qty = 1
		}
		w := math.Pow(0.9, float64(i))
		if strings.EqualFold(trades[i].TakerSide, "bid") {
			buyVol += qty * w
		} else if strings.EqualFold(trades[i].TakerSide, "ask") {
			sellVol += qty * w
		}
	}
	total := buyVol + sellVol
	if total <= 0 {
		return 0
	}
	return (buyVol - sellVol) / total
}

func computeRSI(ticks []PriceTick, period int) float64 {
	if len(ticks) < 3 {
		return 50.0
	}
	start := len(ticks) - period - 1
	if start < 0 {
		start = 0
	}
	var gains, losses float64
	var count int
	for i := start + 1; i < len(ticks); i++ {
		delta := ticks[i].Mid - ticks[i-1].Mid
		if delta > 0 {
			gains += delta
		} else {
			losses += -delta
		}
		count++
	}
	if count == 0 {
		return 50.0
	}
	avgGain := gains / float64(count)
	avgLoss := losses / float64(count)
	if avgLoss == 0 {
		if avgGain == 0 {
			return 50.0
		}
		return 100.0
	}
	rs := avgGain / avgLoss
	return 100.0 - (100.0 / (1.0 + rs))
}

func computeZScoreAndVolBps(ticks []PriceTick, window int) (float64, float64) {
	if len(ticks) < 4 {
		return 0, 0
	}
	start := len(ticks) - window
	if start < 0 {
		start = 0
	}
	slice := ticks[start:]
	var sum float64
	for _, tk := range slice {
		sum += tk.Mid
	}
	mean := sum / float64(len(slice))
	if mean <= 0 {
		return 0, 0
	}
	var sq float64
	for _, tk := range slice {
		d := tk.Mid - mean
		sq += d * d
	}
	std := math.Sqrt(sq / float64(len(slice)))
	volBps := (std / mean) * 10000.0
	if std < 1e-9 {
		return 0, 0
	}
	latest := slice[len(slice)-1].Mid
	return (latest - mean) / std, volBps
}

func round2(v float64) float64 { return math.Round(v*100) / 100 }
func round4(v float64) float64 { return math.Round(v*10000) / 10000 }
func round6(v float64) float64 { return math.Round(v*1000000) / 1000000 }
