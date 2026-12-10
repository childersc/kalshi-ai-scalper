package engine

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/kalshi"
	"kalshi-ai-scalper/internal/ledger"
	"kalshi-ai-scalper/internal/ollama"
	"kalshi-ai-scalper/internal/strategy"
)

// PendingOrder represents a resting Perps maker order awaiting fill or TTL expiry.
type PendingOrder struct {
	OrderID       string    `json:"order_id"`
	ClientOrderID string    `json:"client_order_id"`
	Mode          string    `json:"mode"`
	Ticker        string    `json:"ticker"`
	Side          string    `json:"side"`      // LONG | SHORT
	BookSide      string    `json:"book_side"` // bid | ask
	Action        string    `json:"action"`    // OPEN | CLOSE
	Qty           float64   `json:"qty"`
	Price         float64   `json:"price"`
	Leverage      float64   `json:"leverage"`
	PlacedAt      time.Time `json:"placed_at"`
	ExpiresAt     time.Time `json:"expires_at"`
	AIConfidence  float64   `json:"ai_confidence"`
	AIReason      string    `json:"ai_reason"`
	TriggerReason string    `json:"trigger_reason"`
}

// LogEntry is a structured bot activity feed event.
type LogEntry struct {
	Timestamp time.Time `json:"ts"`
	Level     string    `json:"level"` // INFO | TRADE | AI | WARN | ERROR
	Message   string    `json:"message"`
}

// StateSnapshot is the full real-time Perps payload streamed to the desktop UI.
type StateSnapshot struct {
	Running            bool                            `json:"running"`
	BotStatus          string                          `json:"bot_status"`
	PipelineNote       string                          `json:"pipeline_note"`
	HaltedReason       string                          `json:"halted_reason"`
	TickSeq            int64                           `json:"tick_seq"`
	LastPollError      string                          `json:"last_poll_error"`
	LastOllamaError    string                          `json:"last_ollama_error"`
	Mode               config.ExecutionMode            `json:"mode"`
	StrategyMode       config.StrategyMode             `json:"strategy_mode"`
	SignalThreshold    float64                         `json:"signal_threshold"`
	TakeProfitBps      float64                         `json:"take_profit_bps"`
	StopLossBps        float64                         `json:"stop_loss_bps"`
	TrailingStopBps    float64                         `json:"trailing_stop_bps"`
	MaxHoldSeconds     int                             `json:"max_hold_seconds"`
	ActiveOllamaModel  string                          `json:"active_ollama_model"`
	ActiveTicker       string                          `json:"active_ticker"`
	Market             *kalshi.PerpMarket              `json:"market"`
	Orderbook          *kalshi.Orderbook               `json:"orderbook"`
	RecentTrades       []kalshi.PerpTrade              `json:"recent_trades"`
	Microstructure     strategy.MicrostructureSnapshot `json:"microstructure"`
	PriceTicks         []strategy.PriceTick            `json:"price_ticks"`
	LastQuantSignal    strategy.QuantSignal            `json:"last_quant_signal"`
	LastAIDecision     *ollama.Decision                `json:"last_ai_decision"`
	AIDecisionHistory  []ollama.Decision               `json:"ai_decision_history"`
	AIThinking         bool                            `json:"ai_thinking"`
	OllamaConnected    bool                            `json:"ollama_connected"`
	OllamaModels       []ollama.ModelInfo              `json:"ollama_models"`
	KalshiAuthOK       bool                            `json:"kalshi_auth_ok"`
	KalshiKeyAlgo      string                          `json:"kalshi_key_algo"`
	LiveCashUSD        float64                         `json:"live_cash_usd"`
	LiveEquityUSD      float64                         `json:"live_equity_usd"`
	LiveMaintMarginUSD float64                         `json:"live_maint_margin_usd"`
	LivePositions      []kalshi.MarginPosition         `json:"live_positions"`
	LiveRisk           *kalshi.MarginRiskResponse      `json:"live_risk"`
	PendingOrders      []PendingOrder                  `json:"pending_orders"`
	OpenPositions      []ledger.OpenPosition           `json:"open_positions"`
	Stats              ledger.PerformanceStats         `json:"stats"`
	RecentClosedTrades []ledger.ClosedTrade            `json:"recent_closed_trades"`
	RecentExecutions   []ledger.ExecutionRecord        `json:"recent_executions"`
	Logs               []LogEntry                      `json:"logs"`
	UpdatedAt          time.Time                       `json:"updated_at"`
}

// Engine coordinates Kalshi Perps (/trade-api/v2/margin/*) polling, quant + Ollama AI scalping, execution, and UI streaming.
type Engine struct {
	cfgStore *config.Store
	ledger   *ledger.Ledger

	mu                 sync.RWMutex
	kalshiClient       *kalshi.Client
	ollamaClient       *ollama.Client
	tracker            *strategy.IndicatorTracker
	feedCancel         context.CancelFunc
	running            bool
	botStatus          string
	pipelineNote       string
	haltedReason       string
	tickSeq            int64
	lastPollError      string
	lastOllamaError    string
	activeMarket       *kalshi.PerpMarket
	activeBook         *kalshi.Orderbook
	recentTrades       []kalshi.PerpTrade
	lastSnap           strategy.MicrostructureSnapshot
	lastQuant          strategy.QuantSignal
	lastAI             *ollama.Decision
	aiHistory          []ollama.Decision
	aiThinking         atomic.Bool
	lastAICallAt       time.Time
	lastAICallWasExec  bool
	lastEntryAt        time.Time
	ollamaConnected    bool
	ollamaModels       []ollama.ModelInfo
	kalshiAuthOK       bool
	kalshiKeyAlgo      string
	liveCashUSD        float64
	liveEquityUSD      float64
	liveMaintMarginUSD float64
	liveBalanceReady   bool
	lastBalanceSync    time.Time
	livePositions      []kalshi.MarginPosition
	liveRisk           *kalshi.MarginRiskResponse
	makerFeesByTicker  map[string]float64 // in bps
	takerFeesByTicker  map[string]float64 // in bps
	pendingOrders      map[string]*PendingOrder
	logs               []LogEntry

	subMu       sync.Mutex
	subscribers map[chan []byte]struct{}
}

// New creates a new Perps Engine instance.
func New(cfgStore *config.Store, l *ledger.Ledger) *Engine {
	e := &Engine{
		cfgStore:          cfgStore,
		ledger:            l,
		tracker:           strategy.NewIndicatorTracker(200),
		botStatus:         "WATCHING LIVE PERPS (Click Start Bot to trade)",
		makerFeesByTicker: make(map[string]float64),
		takerFeesByTicker: make(map[string]float64),
		pendingOrders:     make(map[string]*PendingOrder),
		subscribers:       make(map[chan []byte]struct{}),
	}
	e.ReloadClients()
	e.addLog("INFO", "Kalshi Perps AI Scalper initialized (/trade-api/v2/margin/*). Default mode: PAPER ($12.00 virtual collateral on live Perps book).")
	return e
}

// StartMarketFeed launches the always-on live Kalshi Perps market data loop so charts & orderbooks tick immediately on launch.
func (e *Engine) StartMarketFeed() {
	e.mu.Lock()
	if e.feedCancel != nil {
		e.mu.Unlock()
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	e.feedCancel = cancel
	e.mu.Unlock()

	go e.feedLoop(ctx)
}

// Shutdown cleanly stops both automated trading and the live data feed.
func (e *Engine) Shutdown() {
	e.Stop("Shutdown")
	e.mu.Lock()
	if e.feedCancel != nil {
		e.feedCancel()
		e.feedCancel = nil
	}
	e.mu.Unlock()
}

// ReloadClients rebuilds Kalshi Perps & Ollama clients from current config.
func (e *Engine) ReloadClients() {
	cfg := e.cfgStore.Get()

	var signer *kalshi.Signer
	var keyAlgo string
	if cfg.KalshiAPIKeyID != "" {
		if pemBytes, err := cfg.ResolvePrivateKeyPEM(); err == nil {
			if s, err := kalshi.NewSigner(cfg.KalshiAPIKeyID, pemBytes); err == nil {
				signer = s
				keyAlgo = string(s.Algorithm)
			} else {
				e.addLog("WARN", "Kalshi private key parse error: "+err.Error())
			}
		}
	}

	e.mu.Lock()
	e.kalshiClient = kalshi.NewClient(cfg.EffectiveBaseURL(), signer)
	e.kalshiKeyAlgo = keyAlgo
	e.kalshiAuthOK = signer != nil
	e.ollamaClient = ollama.NewClient(cfg.OllamaURL, time.Duration(cfg.OllamaTimeoutSec)*time.Second)
	e.lastOllamaError = ""
	e.lastAICallAt = time.Time{}
	e.mu.Unlock()
	e.broadcast()
}

// KalshiClient returns the current Kalshi Perps API client.
func (e *Engine) KalshiClient() *kalshi.Client {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.kalshiClient
}

// OllamaClient returns the current Ollama client.
func (e *Engine) OllamaClient() *ollama.Client {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.ollamaClient
}

// CheckOllama pings local Ollama, refreshes available models, and auto-selects an installed model if the configured one isn't present.
func (e *Engine) CheckOllama(ctx context.Context) ([]ollama.ModelInfo, error) {
	oc := e.OllamaClient()
	models, err := oc.ListModels(ctx)
	e.mu.Lock()
	if err != nil {
		e.ollamaConnected = false
		e.ollamaModels = nil
		e.lastOllamaError = err.Error()
		e.mu.Unlock()
		e.broadcast()
		return nil, err
	}
	e.ollamaConnected = true
	e.ollamaModels = models
	e.lastOllamaError = ""
	e.mu.Unlock()

	if len(models) > 0 {
		cfg := e.cfgStore.Get()
		found := false
		for _, m := range models {
			if strings.EqualFold(m.Name, cfg.OllamaModel) || strings.HasPrefix(strings.ToLower(m.Name), strings.ToLower(cfg.OllamaModel)+":") {
				found = true
				if cfg.OllamaModel != m.Name {
					cfg.OllamaModel = m.Name
					_ = e.cfgStore.Save(&cfg)
				}
				break
			}
		}
		if !found {
			// Pick fastest available chat model: prefer non-vision, non-embed models first
			chosen := ""
			for _, m := range models {
				lower := strings.ToLower(m.Name)
				if !strings.Contains(lower, "embed") && !strings.Contains(lower, "nomic") &&
					!strings.Contains(lower, "vl") && !strings.Contains(lower, "vision") &&
					!strings.Contains(lower, "llava") && !strings.Contains(lower, "bakllava") {
					chosen = m.Name
					break
				}
			}
			if chosen == "" {
				for _, m := range models {
					lower := strings.ToLower(m.Name)
					if !strings.Contains(lower, "embed") && !strings.Contains(lower, "nomic") {
						chosen = m.Name
						break
					}
				}
			}
			if chosen == "" {
				chosen = models[0].Name
			}
			cfg.OllamaModel = chosen
			_ = e.cfgStore.Save(&cfg)
			e.addLog("INFO", fmt.Sprintf("Auto-selected installed local Ollama model: %s", chosen))
		}
	} else {
		e.mu.Lock()
		e.lastOllamaError = "Ollama is running, but no models are installed. Run: ollama pull qwen2.5:3b"
		e.mu.Unlock()
	}

	e.broadcast()
	return models, nil
}

// SyncMarginAccount authenticates against /margin/balance, /margin/positions, /margin/risk, and /margin/fee_tiers.
func (e *Engine) SyncMarginAccount(ctx context.Context) (*kalshi.MarginBalanceResponse, error) {
	kc := e.KalshiClient()
	if kc.Signer == nil {
		return nil, errors.New("no Kalshi API key/private key configured")
	}
	bal, err := kc.GetMarginBalance(ctx, true)
	if err != nil {
		e.mu.Lock()
		e.kalshiAuthOK = false
		e.mu.Unlock()
		return nil, err
	}

	positions, _ := kc.GetMarginPositions(ctx, "")
	risk, _ := kc.GetMarginRisk(ctx)
	fees, _ := kc.GetMarginFeeTiers(ctx)

	cfg := e.cfgStore.Get()
	var availCash, equity, maintMargin float64
	foundSub := false
	for _, sb := range bal.SubaccountBalances {
		if sb.Subaccount == cfg.UseSubaccount {
			availCash = kalshi.ParseFloat(sb.AvailableBalance)
			equity = kalshi.ParseFloat(sb.AccountEquity)
			maintMargin = kalshi.ParseFloat(sb.MaintenanceMargin)
			foundSub = true
			break
		}
	}
	if !foundSub && len(bal.SubaccountBalances) > 0 {
		sb := bal.SubaccountBalances[0]
		availCash = kalshi.ParseFloat(sb.AvailableBalance)
		equity = kalshi.ParseFloat(sb.AccountEquity)
		maintMargin = kalshi.ParseFloat(sb.MaintenanceMargin)
	}
	settled := kalshi.ParseFloat(bal.SettledFunds)
	if availCash == 0 && settled > 0 {
		availCash = settled
	}
	if equity == 0 && settled > 0 {
		equity = settled
	}

	e.mu.Lock()
	e.kalshiAuthOK = true
	e.liveCashUSD = availCash
	e.liveEquityUSD = equity
	e.liveMaintMarginUSD = maintMargin
	e.liveBalanceReady = true
	e.lastBalanceSync = time.Now()
	e.livePositions = positions
	e.liveRisk = risk
	if fees != nil {
		for tkr, r := range fees.MakerFeeRates {
			e.makerFeesByTicker[strings.ToUpper(tkr)] = r * 10000.0
		}
		for tkr, r := range fees.TakerFeeRates {
			e.takerFeesByTicker[strings.ToUpper(tkr)] = r * 10000.0
		}
	}
	e.mu.Unlock()
	e.broadcast()
	return bal, nil
}

// SelectInstrument switches the active Perps ticker and immediately fetches a fresh market + orderbook snapshot.
func (e *Engine) SelectInstrument(ctx context.Context, ticker string) error {
	ticker = strings.ToUpper(strings.TrimSpace(ticker))
	if ticker == "" {
		return errors.New("perps ticker is required (e.g. KXBTCPERP)")
	}
	if !strings.Contains(ticker, "PERP") {
		return fmt.Errorf("%s is not a Kalshi Perps ticker (must end in PERP, e.g. KXBTCPERP)", ticker)
	}
	if _, err := e.KalshiClient().GetPerpMarket(ctx, ticker); err != nil {
		return fmt.Errorf("perps market %s not available: %w", ticker, err)
	}

	cfg := e.cfgStore.Get()
	cfg.ActiveTicker = ticker
	if err := e.cfgStore.Save(&cfg); err != nil {
		return err
	}

	e.mu.Lock()
	e.tracker.Reset(ticker)
	e.activeMarket = nil
	e.activeBook = nil
	e.recentTrades = nil
	e.lastPollError = ""
	e.mu.Unlock()

	e.addLog("INFO", fmt.Sprintf("Switched active Perps instrument to %s", ticker))
	err := e.PollOnce(ctx, false)
	e.broadcast()
	return err
}

// Start activates automated Perps scalping on the live feed and triggers an immediate evaluation.
func (e *Engine) Start() error {
	cfg := e.cfgStore.Get()
	if cfg.ActiveTicker == "" {
		return errors.New("select a Kalshi Perps ticker first (e.g. KXBTCPERP)")
	}
	if (cfg.Mode == config.ModeLive || cfg.Mode == config.ModeDemo) && !e.isAuthConfigured() {
		return fmt.Errorf("%s mode requires a valid Kalshi API Key ID and Private Key in Settings", cfg.Mode)
	}

	e.mu.Lock()
	e.running = true
	e.haltedReason = ""
	e.lastAICallAt = time.Time{} // Force immediate AI evaluation on Start!
	e.botStatus = fmt.Sprintf("TRADING (%s | %s)", cfg.Mode, cfg.StrategyMode)
	e.pipelineNote = "Starting scan on " + cfg.ActiveTicker + "..."
	e.mu.Unlock()

	e.StartMarketFeed()
	e.addLog("INFO", fmt.Sprintf("Automated Perps Bot STARTED in %s mode (%s) on %s (model: %s)", cfg.Mode, cfg.StrategyMode, cfg.ActiveTicker, cfg.OllamaModel))
	e.broadcast()

	// Refresh Ollama models & kick an immediate tick without waiting for next poll interval
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		defer cancel()
		if cfg.StrategyMode != config.StrategyQuantOnly {
			_, _ = e.CheckOllama(ctx)
		}
		_ = e.PollOnce(ctx, true)
	}()
	return nil
}

// TriggerAIAnalysisNow forces an immediate local Ollama analysis on the current live Perps snapshot.
func (e *Engine) TriggerAIAnalysisNow() error {
	cfg := e.cfgStore.Get()
	e.mu.RLock()
	mkt := e.activeMarket
	ob := e.activeBook
	trades := e.recentTrades
	snap := e.lastSnap
	quantSig := e.lastQuant
	e.mu.RUnlock()
	if mkt == nil || ob == nil {
		return errors.New("waiting for live Perps market data first")
	}
	e.mu.Lock()
	e.lastAICallAt = time.Time{}
	e.mu.Unlock()
	pos := e.ledger.GetPosition(string(cfg.Mode), mkt.Ticker)
	e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, pos, false)
	return nil
}

// Stop pauses automated execution while keeping the live market data feed running.
func (e *Engine) Stop(reason string) {
	e.mu.Lock()
	e.running = false
	if reason != "" {
		e.haltedReason = reason
		e.botStatus = "HALTED: " + reason
		e.pipelineNote = "Halted: " + reason
	} else {
		e.botStatus = "WATCHING LIVE PERPS (Trading Paused)"
		e.pipelineNote = "Paused — live feed streaming, click Start Bot to resume."
	}
	e.mu.Unlock()
	if reason != "" {
		e.addLog("WARN", "Bot halted: "+reason)
	} else {
		e.addLog("INFO", "Automated trading paused (live feed still active).")
	}
	e.broadcast()
}

// EmergencyKillSwitch stops trading, cancels ALL resting Perps orders (/margin/orders), and optionally flattens ALL open positions.
func (e *Engine) EmergencyKillSwitch(ctx context.Context, flatten bool) error {
	e.Stop("EMERGENCY KILL SWITCH TRIGGERED")
	cfg := e.cfgStore.Get()

	e.mu.Lock()
	e.pendingOrders = make(map[string]*PendingOrder)
	e.mu.Unlock()

	if (cfg.Mode == config.ModeDemo || cfg.Mode == config.ModeLive) && e.isAuthConfigured() {
		if err := e.KalshiClient().CancelAllMarginOrders(ctx); err != nil {
			e.addLog("ERROR", "Kill switch CancelAllMarginOrders error: "+err.Error())
		} else {
			e.addLog("WARN", "Kill switch: Cancelled ALL resting Perps orders on Kalshi.")
		}
	}

	if flatten {
		openPos := e.ledger.OpenPositions(string(cfg.Mode))
		for _, p := range openPos {
			if err := e.ManualClosePosition(ctx, p.Ticker, "Kill switch emergency flatten"); err != nil {
				e.addLog("WARN", fmt.Sprintf("Kill switch flatten %s: %v", p.Ticker, err))
			}
		}
	}
	e.broadcast()
	return nil
}

func (e *Engine) feedLoop(ctx context.Context) {
	go func() {
		c, cancel := context.WithTimeout(ctx, 4*time.Second)
		defer cancel()
		_, _ = e.CheckOllama(c)
	}()

	for {
		cfg := e.cfgStore.Get()
		select {
		case <-ctx.Done():
			return
		default:
		}

		e.mu.RLock()
		tradeEnabled := e.running
		e.mu.RUnlock()

		tickCtx, cancel := context.WithTimeout(ctx, 10*time.Second)
		err := e.PollOnce(tickCtx, tradeEnabled)
		cancel()
		if err != nil && ctx.Err() == nil {
			e.mu.Lock()
			e.lastPollError = err.Error()
			e.pipelineNote = "Data poll error: " + err.Error()
			e.mu.Unlock()
			e.addLog("WARN", "Perps poll error: "+err.Error())
			e.broadcast()
		}

		sleepMs := cfg.PollIntervalMs
		if sleepMs < 250 {
			sleepMs = 250
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(time.Duration(sleepMs) * time.Millisecond):
		}
	}
}

func (e *Engine) feeRatesBps(cfg config.Config, ticker string) (makerBps, takerBps float64) {
	makerBps = cfg.DefaultMakerFeeBps
	takerBps = cfg.DefaultTakerFeeBps
	e.mu.RLock()
	if v, ok := e.makerFeesByTicker[strings.ToUpper(ticker)]; ok && v >= 0 {
		makerBps = v
	}
	if v, ok := e.takerFeesByTicker[strings.ToUpper(ticker)]; ok && v > 0 {
		takerBps = v
	}
	e.mu.RUnlock()
	return makerBps, takerBps
}

// PollOnce pulls live Kalshi Perps market, orderbook, and trades, updating indicators and (if tradeEnabled) executing strategy.
func (e *Engine) PollOnce(ctx context.Context, tradeEnabled bool) error {
	cfg := e.cfgStore.Get()
	if cfg.ActiveTicker == "" {
		return errors.New("no active Perps ticker selected")
	}
	kc := e.KalshiClient()

	var (
		mkt    *kalshi.PerpMarket
		ob     *kalshi.Orderbook
		trades []kalshi.PerpTrade
		mErr   error
		oErr   error
		wg     sync.WaitGroup
	)
	wg.Add(3)
	go func() {
		defer wg.Done()
		mkt, mErr = kc.GetPerpMarket(ctx, cfg.ActiveTicker)
	}()
	go func() {
		defer wg.Done()
		ob, oErr = kc.GetPerpOrderbook(ctx, cfg.ActiveTicker, 10)
	}()
	go func() {
		defer wg.Done()
		trades, _ = kc.GetPerpTrades(ctx, cfg.ActiveTicker, 30)
	}()
	wg.Wait()

	if mErr != nil {
		// Even if ActiveTicker fails, ALWAYS mark and auto-exit any open positions on other tickers!
		e.manageBackgroundOpenPositions(ctx, cfg, tradeEnabled, "")
		return fmt.Errorf("get perp market %s: %w", cfg.ActiveTicker, mErr)
	}
	if oErr != nil {
		e.manageBackgroundOpenPositions(ctx, cfg, tradeEnabled, "")
		return fmt.Errorf("get perp orderbook %s: %w", cfg.ActiveTicker, oErr)
	}

	if ob.BestBid == 0 {
		ob.BestBid = kalshi.ParseFloat(mkt.Bid)
	}
	if ob.BestAsk == 0 {
		ob.BestAsk = kalshi.ParseFloat(mkt.Ask)
	}
	if ob.BestBid > 0 && ob.BestAsk > 0 {
		ob.MidPrice = math.Round(((ob.BestBid+ob.BestAsk)/2.0)*1000000) / 1000000
		ob.Spread = math.Round((ob.BestAsk-ob.BestBid)*1000000) / 1000000
		if ob.MidPrice > 0 {
			ob.SpreadBps = math.Round((ob.Spread/ob.MidPrice)*1000000) / 100.0
		}
	}

	if (cfg.Mode == config.ModeDemo || cfg.Mode == config.ModeLive) && kc.Signer != nil && time.Since(e.lastBalanceSync) > 15*time.Second {
		go func() {
			c, cancel := context.WithTimeout(context.Background(), 5*time.Second)
			defer cancel()
			_, _ = e.SyncMarginAccount(c)
		}()
	}

	makerBps, takerBps := e.feeRatesBps(cfg, cfg.ActiveTicker)

	e.mu.Lock()
	e.tickSeq++
	e.lastPollError = ""
	e.activeMarket = mkt
	e.activeBook = ob
	e.recentTrades = trades
	snap := e.tracker.Update(mkt, ob, trades, makerBps, takerBps)
	e.lastSnap = snap
	e.mu.Unlock()

	pos := e.ledger.UpdateMark(string(cfg.Mode), cfg.ActiveTicker, ob.BestBid, ob.BestAsk, ob.MidPrice)
	e.reconcilePendingOrders(ctx, cfg, ob, makerBps)
	pos = e.ledger.GetPosition(string(cfg.Mode), cfg.ActiveTicker)

	// Always mark-to-market & auto-close any open positions on OTHER tickers (so browsing charts never strands a live trade!)
	e.manageBackgroundOpenPositions(ctx, cfg, tradeEnabled, cfg.ActiveTicker)

	quantSig := strategy.EvaluateEntry(cfg, mkt, snap, makerBps, takerBps)
	e.mu.Lock()
	e.lastQuant = quantSig
	if !tradeEnabled {
		e.pipelineNote = fmt.Sprintf("Live feed active (Tick #%d) — %s", e.tickSeq, quantSig.Reason)
	}
	e.mu.Unlock()

	if !tradeEnabled {
		e.broadcast()
		return nil
	}

	// 1. Tick-by-tick position exit management (NEVER waits on Ollama!)
	if pos != nil && pos.Qty > 0 {
		exitDec := strategy.EvaluatePositionExit(cfg, snap, strategy.ActivePositionView{
			Ticker:           pos.Ticker,
			Side:             pos.Side,
			Qty:              pos.Qty,
			EntryPrice:       pos.EntryPrice,
			BestFavorableBps: pos.BestFavorableBps,
			HoldSeconds:      time.Since(pos.OpenedAt).Seconds(),
		})
		e.setPipelineNote(fmt.Sprintf("Managing %s %.2f %s (%+.1f bps | TP +%.0f / SL -%.0f bps)",
			pos.Side, pos.Qty, pos.Ticker, exitDec.UnrealizedBps, cfg.TakeProfitBps, cfg.StopLossBps))
		if exitDec.ShouldExit {
			if err := e.executeExit(ctx, cfg, mkt, ob, pos, exitDec.ExitPrice, exitDec.UseTaker, exitDec.Reason); err != nil {
				e.addLog("ERROR", "Perps exit failed: "+err.Error())
			}
			e.broadcast()
			return nil
		}

		if cfg.StrategyMode != config.StrategyQuantOnly {
			e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, pos, true)
		}
		e.broadcast()
		return nil
	}

	// 2. Risk Circuit Breakers before opening any new Perps position
	stats := e.currentStats(cfg)
	if stats.DailyNetPnLUSD <= -cfg.MaxDailyLossUSD {
		e.Stop(fmt.Sprintf("Daily max loss limit hit ($%.2f <= -$%.2f)", stats.DailyNetPnLUSD, cfg.MaxDailyLossUSD))
		return nil
	}
	if cfg.MaxConsecutiveLosses > 0 && stats.ConsecutiveLosses >= cfg.MaxConsecutiveLosses {
		e.Stop(fmt.Sprintf("Consecutive loss guardrail hit (%d straight losses)", stats.ConsecutiveLosses))
		return nil
	}
	if rem := time.Duration(cfg.CooldownSeconds)*time.Second - time.Since(e.lastEntryAt); rem > 0 {
		e.setPipelineNote(fmt.Sprintf("Post-trade cooldown: %.0fs remaining", rem.Seconds()))
		e.broadcast()
		return nil
	}
	if e.hasPendingOrderFor(cfg.ActiveTicker) {
		e.setPipelineNote("Waiting for resting MAKER limit order fill (auto-cancels at TTL)")
		e.broadcast()
		return nil
	}

	// 3. Entry Decision Flow by StrategyMode
	switch cfg.StrategyMode {
	case config.StrategyQuantOnly:
		if quantSig.SetupTriggered && (quantSig.Action == "LONG" || quantSig.Action == "SHORT") {
			e.setPipelineNote(fmt.Sprintf("Quant triggered %s — executing...", quantSig.Action))
			if err := e.executeEntry(ctx, cfg, mkt, ob, quantSig.Action, quantSig.EntryStyle, quantSig.TargetPrice, 0, math.Abs(quantSig.Score), quantSig.Reason, "Quant microstructure signal"); err != nil {
				e.addLog("WARN", "Entry skipped: "+err.Error())
			}
		} else {
			e.setPipelineNote("Quant scanning: " + quantSig.Reason)
		}

	case config.StrategyHybridAI:
		if quantSig.SetupTriggered {
			// Zero-latency fast-path: if fresh cached Ollama bias already agrees with quant, execute in 0ms without blocking!
			e.mu.RLock()
			cachedAI := e.lastAI
			e.mu.RUnlock()
			maxAge := time.Duration(maxInt(20, cfg.AICallIntervalSec*3)) * time.Second
			var cachedFresh bool
			if cachedAI != nil {
				if ts, err := time.Parse(time.RFC3339, cachedAI.Timestamp); err == nil && time.Since(ts) <= maxAge {
					cachedFresh = true
				}
			}
			if cachedFresh && cachedAI.Action == quantSig.Action && cachedAI.Confidence >= cfg.MinAIConfidence {
				style := cachedAI.EntryStyle
				if !cfg.PreferMakerOrders {
					style = "TAKER"
				}
				e.setPipelineNote(fmt.Sprintf("⚡ Instant Hybrid %s (cached Ollama %.0f%% + quant %+.2f)", quantSig.Action, cachedAI.Confidence*100, quantSig.Score))
				if err := e.executeEntry(ctx, cfg, mkt, ob, quantSig.Action, style, quantSig.TargetPrice, 0, cachedAI.Confidence, cachedAI.Reasoning, "Instant Hybrid (cached Ollama bias + quant)"); err != nil {
					e.addLog("WARN", "Fast-path entry skipped: "+err.Error())
				}
				// Refresh Ollama bias asynchronously in background
				e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, nil, false)
			} else {
				e.setPipelineNote(fmt.Sprintf("Quant triggered %s (score %+.2f) → Consulting Ollama (%s)...", quantSig.Action, quantSig.Score, cfg.OllamaModel))
				e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, nil, true)
			}
		} else {
			e.setPipelineNote(fmt.Sprintf("Scanning %s (%s) • Background Ollama refresh every %ds", cfg.ActiveTicker, quantSig.Reason, cfg.AICallIntervalSec))
			if snap.TickCount >= 3 && snap.BestBid > 0 && snap.BestAsk > 0 {
				e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, nil, false)
			}
		}

	case config.StrategyAIAutonomous:
		if mkt.IsTradable() && snap.BestBid > 0 && snap.BestAsk > 0 && snap.SpreadBps <= cfg.MaxSpreadBps {
			e.setPipelineNote(fmt.Sprintf("AI Autonomous active (%s) • Consulting every %ds", cfg.OllamaModel, cfg.AICallIntervalSec))
			e.maybeTriggerOllamaAsync(cfg, mkt, ob, trades, snap, quantSig, nil, true)
		} else {
			e.setPipelineNote("AI Autonomous waiting: " + quantSig.Reason)
		}
	}

	e.broadcast()
	return nil
}

// manageBackgroundOpenPositions marks-to-market and enforces TP/SL/Trailing/MaxHold exits on ANY open positions
// whose ticker differs from the currently viewed ActiveTicker (or when ActiveTicker fails to poll).
func (e *Engine) manageBackgroundOpenPositions(ctx context.Context, cfg config.Config, tradeEnabled bool, skipTicker string) {
	openList := e.ledger.OpenPositions(string(cfg.Mode))
	if len(openList) == 0 {
		return
	}
	kc := e.KalshiClient()
	for _, p := range openList {
		if p.Qty <= 0 || strings.EqualFold(p.Ticker, skipTicker) {
			continue
		}
		ob, err := kc.GetPerpOrderbook(ctx, p.Ticker, 5)
		if err != nil {
			continue
		}
		mkt, _ := kc.GetPerpMarket(ctx, p.Ticker)
		if mkt != nil {
			if ob.BestBid == 0 {
				ob.BestBid = kalshi.ParseFloat(mkt.Bid)
			}
			if ob.BestAsk == 0 {
				ob.BestAsk = kalshi.ParseFloat(mkt.Ask)
			}
		}
		if ob.BestBid > 0 && ob.BestAsk > 0 {
			ob.MidPrice = math.Round(((ob.BestBid+ob.BestAsk)/2.0)*1000000) / 1000000
		}
		updatedPos := e.ledger.UpdateMark(string(cfg.Mode), p.Ticker, ob.BestBid, ob.BestAsk, ob.MidPrice)
		if updatedPos == nil || !tradeEnabled {
			continue
		}
		bgSnap := strategy.MicrostructureSnapshot{
			Ticker:   p.Ticker,
			BestBid:  ob.BestBid,
			BestAsk:  ob.BestAsk,
			MidPrice: ob.MidPrice,
		}
		exitDec := strategy.EvaluatePositionExit(cfg, bgSnap, strategy.ActivePositionView{
			Ticker:           updatedPos.Ticker,
			Side:             updatedPos.Side,
			Qty:              updatedPos.Qty,
			EntryPrice:       updatedPos.EntryPrice,
			BestFavorableBps: updatedPos.BestFavorableBps,
			HoldSeconds:      time.Since(updatedPos.OpenedAt).Seconds(),
		})
		if exitDec.ShouldExit {
			if err := e.executeExit(ctx, cfg, mkt, ob, updatedPos, exitDec.ExitPrice, exitDec.UseTaker, exitDec.Reason); err != nil {
				e.addLog("ERROR", fmt.Sprintf("Background Perps exit (%s) failed: %v", updatedPos.Ticker, err))
			}
		}
	}
}

func (e *Engine) setPipelineNote(note string) {
	e.mu.Lock()
	e.pipelineNote = note
	e.mu.Unlock()
}

func (e *Engine) maybeTriggerOllamaAsync(cfg config.Config, mkt *kalshi.PerpMarket, ob *kalshi.Orderbook, trades []kalshi.PerpTrade, snap strategy.MicrostructureSnapshot, quantSig strategy.QuantSignal, pos *ledger.OpenPosition, allowExecute bool) {
	if cfg.OllamaModel == "" {
		e.mu.Lock()
		e.lastOllamaError = "No Ollama model selected — open Settings or pull a model (e.g. ollama pull qwen2.5:7b)"
		e.mu.Unlock()
		return
	}
	e.mu.RLock()
	sinceLast := time.Since(e.lastAICallAt)
	lastWasExec := e.lastAICallWasExec
	e.mu.RUnlock()
	// Never let a neutral visibility scan block a real quant-triggered trade confirmation
	if sinceLast < time.Duration(cfg.AICallIntervalSec)*time.Second && !(allowExecute && !lastWasExec) {
		return
	}
	if !e.aiThinking.CompareAndSwap(false, true) {
		return
	}
	e.mu.Lock()
	e.lastAICallAt = time.Now()
	e.lastAICallWasExec = allowExecute
	e.mu.Unlock()
	e.broadcast() // Immediately show "Consulting local Ollama..." indicator in UI!

	stats := e.currentStats(cfg)
	pCtx := ollama.PromptContext{
		Ticker:            mkt.Ticker,
		Title:             mkt.Title,
		AssetClass:        mkt.AssetClass,
		Leverage:          strategy.EffectiveLeverage(cfg, mkt),
		BestBid:           snap.BestBid,
		BestAsk:           snap.BestAsk,
		MidPrice:          snap.MidPrice,
		ReferencePrice:    snap.ReferencePrice,
		BasisBps:          snap.BasisBps,
		SpreadBps:         snap.SpreadBps,
		OBI:               snap.OBI,
		TapeDelta:         snap.TapeDelta,
		EMAFast:           snap.EMAFast,
		EMASlow:           snap.EMASlow,
		EMADiffBps:        snap.EMADiffBps,
		RSI14:             snap.RSI14,
		ZScore:            snap.ZScore,
		VolatilityBps:     snap.VolatilityBps,
		MakerRTFeeBps:     snap.MakerRTFeeBps,
		TakerRTFeeBps:     snap.TakerRTFeeBps,
		TopBids:           strategy.FormatBookSummary(ob.Bids, 5),
		TopAsks:           strategy.FormatBookSummary(ob.Asks, 5),
		RecentTape:        strategy.FormatTapeSummary(trades, 8),
		QuantSuggestion:   quantSig.Action,
		QuantScore:        quantSig.Score,
		QuantReason:       quantSig.Reason,
		AvailableCashUSD:  stats.AvailableCashUSD,
		MaxMarginUSD:      cfg.MaxMarginPerTradeUSD,
		DefaultTPBps:      cfg.TakeProfitBps,
		DefaultSLBps:      cfg.StopLossBps,
		RecentWinRatePct:  stats.WinRatePct,
		ConsecutiveLosses: stats.ConsecutiveLosses,
	}
	if pos != nil {
		pCtx.HasPosition = true
		pCtx.PositionSide = pos.Side
		pCtx.PositionQty = pos.Qty
		pCtx.PositionEntry = pos.EntryPrice
		pCtx.PositionUnrealUSD = pos.UnrealizedPnLUSD
		pCtx.PositionPnLBps = pos.UnrealizedBps
		pCtx.PositionHoldSec = time.Since(pos.OpenedAt).Seconds()
	}

	go func() {
		defer e.aiThinking.Store(false)
		ctx, cancel := context.WithTimeout(context.Background(), time.Duration(cfg.OllamaTimeoutSec)*time.Second)
		defer cancel()

		dec, err := e.OllamaClient().DecideScalp(ctx, cfg.OllamaModel, cfg.OllamaTemperature, pCtx)
		if err != nil {
			isTimeout := errors.Is(err, context.DeadlineExceeded) || strings.Contains(strings.ToLower(err.Error()), "deadline exceeded") || strings.Contains(strings.ToLower(err.Error()), "timeout")
			e.mu.Lock()
			if isTimeout {
				// Ollama IS reachable, just this model took too long (e.g. heavy 7B/8B vision or thinking model)
				e.ollamaConnected = true
				e.lastOllamaError = fmt.Sprintf("Model '%s' timed out after %ds — heavy/vision models are slow for scalping. Try 'ollama pull qwen2.5:3b' or switch to Quant Only.", cfg.OllamaModel, cfg.OllamaTimeoutSec)
			} else {
				e.ollamaConnected = false
				e.lastOllamaError = fmt.Sprintf("Model '%s' error: %v", cfg.OllamaModel, err)
			}
			e.mu.Unlock()
			e.addLog("WARN", fmt.Sprintf("Ollama (%s) call failed: %v", cfg.OllamaModel, err))
			e.broadcast()
			return
		}

		e.mu.Lock()
		e.ollamaConnected = true
		e.lastOllamaError = ""
		e.lastAI = dec
		e.aiHistory = append([]ollama.Decision{*dec}, e.aiHistory...)
		if len(e.aiHistory) > 30 {
			e.aiHistory = e.aiHistory[:30]
		}
		stillRunning := e.running
		latestMkt := e.activeMarket
		latestBook := e.activeBook
		e.mu.Unlock()

		e.addLog("AI", fmt.Sprintf("[%s | %dms] %s (conf %.0f%%, %s): %s",
			dec.Model, dec.LatencyMs, dec.Action, dec.Confidence*100, dec.EntryStyle, dec.Reasoning))

		if !allowExecute || !stillRunning || latestMkt == nil || latestBook == nil || latestMkt.Ticker != mkt.Ticker {
			e.broadcast()
			return
		}

		curCfg := e.cfgStore.Get()
		curPos := e.ledger.GetPosition(string(curCfg.Mode), latestMkt.Ticker)

		// Act on AI EXIT signal
		if dec.Action == "EXIT" && curPos != nil && dec.Confidence >= curCfg.MinAIConfidence {
			exitPx := latestBook.BestBid
			if curPos.Side == "SHORT" {
				exitPx = latestBook.BestAsk
			}
			if err := e.executeExit(context.Background(), curCfg, latestMkt, latestBook, curPos, exitPx, true, "Ollama AI exit: "+dec.Reasoning); err != nil {
				e.addLog("ERROR", "AI exit failed: "+err.Error())
			}
			e.broadcast()
			return
		}

		// Act on AI Entry signal
		if curPos == nil && (dec.Action == "LONG" || dec.Action == "SHORT") {
			if dec.Confidence < curCfg.MinAIConfidence {
				e.addLog("INFO", fmt.Sprintf("AI signal %s ignored: confidence %.0f%% < min %.0f%%", dec.Action, dec.Confidence*100, curCfg.MinAIConfidence*100))
				e.broadcast()
				return
			}
			if curCfg.StrategyMode == config.StrategyHybridAI && dec.Action != quantSig.Action {
				e.addLog("INFO", fmt.Sprintf("Hybrid veto: AI wanted %s while quant wanted %s", dec.Action, quantSig.Action))
				e.broadcast()
				return
			}
			if e.hasPendingOrderFor(latestMkt.Ticker) {
				e.broadcast()
				return
			}

			style := dec.EntryStyle
			if !curCfg.PreferMakerOrders {
				style = "TAKER"
			}
			targetPx := quantSig.TargetPrice
			if targetPx <= 0 {
				if dec.Action == "LONG" {
					if style == "MAKER" {
						targetPx = latestBook.BestBid
					} else {
						targetPx = latestBook.BestAsk
					}
				} else {
					if style == "MAKER" {
						targetPx = latestBook.BestAsk
					} else {
						targetPx = latestBook.BestBid
					}
				}
			}
			if err := e.executeEntry(context.Background(), curCfg, latestMkt, latestBook, dec.Action, style, targetPx, 0, dec.Confidence, dec.Reasoning, "Ollama AI confirmed Perps scalp"); err != nil {
				e.addLog("WARN", "AI entry skipped: "+err.Error())
			}
		}
		e.broadcast()
	}()
}

// ManualTrade allows manual LONG or SHORT Perps execution from the UI.
func (e *Engine) ManualTrade(ctx context.Context, action string, qtyOverride float64) error {
	cfg := e.cfgStore.Get()
	e.mu.RLock()
	mkt := e.activeMarket
	ob := e.activeBook
	e.mu.RUnlock()
	if mkt == nil || ob == nil {
		return errors.New("no live Perps market data loaded yet")
	}
	action = strings.ToUpper(strings.TrimSpace(action))
	if action == "BUY_YES" || action == "BUY" {
		action = "LONG"
	} else if action == "BUY_NO" || action == "SELL" {
		action = "SHORT"
	}
	if action != "LONG" && action != "SHORT" {
		return errors.New("action must be LONG or SHORT")
	}
	px := ob.BestAsk
	if action == "SHORT" {
		px = ob.BestBid
	}
	if px <= 0 {
		px = ob.MidPrice
	}
	err := e.executeEntry(ctx, cfg, mkt, ob, action, "TAKER", px, qtyOverride, 1.0, "Manual Perps execution from terminal", "Manual trade")
	e.broadcast()
	return err
}

// ManualClosePosition immediately closes an open Perps position at live bid/ask.
func (e *Engine) ManualClosePosition(ctx context.Context, ticker, reason string) error {
	cfg := e.cfgStore.Get()
	if ticker == "" {
		ticker = cfg.ActiveTicker
	}
	pos := e.ledger.GetPosition(string(cfg.Mode), ticker)
	if pos == nil {
		// If user is viewing a different Perp (or invalid ticker), close the actual open position!
		openList := e.ledger.OpenPositions(string(cfg.Mode))
		if len(openList) > 0 {
			p := openList[0]
			pos = &p
			ticker = p.Ticker
		}
	}
	if pos == nil {
		return fmt.Errorf("no open %s position on %s", cfg.Mode, ticker)
	}
	e.mu.RLock()
	mkt := e.activeMarket
	ob := e.activeBook
	e.mu.RUnlock()
	if ob == nil || ob.Ticker != ticker {
		var err error
		ob, err = e.KalshiClient().GetPerpOrderbook(ctx, ticker, 5)
		if err != nil {
			return err
		}
	}
	if mkt == nil || mkt.Ticker != ticker {
		mkt, _ = e.KalshiClient().GetPerpMarket(ctx, ticker)
	}
	exitPx := ob.BestBid
	if pos.Side == "SHORT" {
		exitPx = ob.BestAsk
	}
	if exitPx <= 0 {
		exitPx = ob.MidPrice
	}
	if reason == "" {
		reason = "Manual close from terminal"
	}
	err := e.executeExit(ctx, cfg, mkt, ob, pos, exitPx, true, reason)
	e.broadcast()
	return err
}

func (e *Engine) executeEntry(ctx context.Context, cfg config.Config, mkt *kalshi.PerpMarket, ob *kalshi.Orderbook, action, style string, targetPrice, qtyOverride, aiConf float64, aiReason, triggerReason string) error {
	side := "LONG"
	bookSide := "bid"
	if action == "SHORT" {
		side = "SHORT"
		bookSide = "ask"
	}

	price := kalshi.SnapTick(targetPrice, mkt.TickSize)
	stats := e.currentStats(cfg)

	var qty, marginReq, effLev float64
	if qtyOverride > 0 {
		qty = kalshi.SnapQuantity(qtyOverride, mkt.MinimumQuantity, mkt.FractionalTradingEnabled)
		effLev = strategy.EffectiveLeverage(cfg, mkt)
		marginReq = (qty * price) / effLev
	} else {
		qty, marginReq, effLev = strategy.ComputePerpPositionSize(cfg, mkt, stats.AvailableCashUSD, stats.MarginUsedUSD, price)
	}

	if qty <= 0 {
		return fmt.Errorf("insufficient $12 margin budget (cash $%.2f, margin used $%.2f) for min qty %s of %s @ $%.4f",
			stats.AvailableCashUSD, stats.MarginUsedUSD, mkt.MinimumQuantity, mkt.Ticker, price)
	}

	clientOrderID := kalshi.NewClientOrderID()
	isMaker := style == "MAKER"
	makerBps, takerBps := e.feeRatesBps(cfg, mkt.Ticker)

	if cfg.Mode == config.ModePaper {
		crosses := !isMaker || (side == "LONG" && ob.BestAsk > 0 && price >= ob.BestAsk) || (side == "SHORT" && ob.BestBid > 0 && price <= ob.BestBid)
		if crosses {
			fillPx := price
			if side == "LONG" && ob.BestAsk > 0 && fillPx > ob.BestAsk {
				fillPx = ob.BestAsk
			}
			if side == "SHORT" && ob.BestBid > 0 && fillPx < ob.BestBid {
				fillPx = ob.BestBid
			}
			fee := kalshi.EstimatePerpFeeUSD(qty, fillPx, takerBps)
			_, err := e.ledger.RecordOpen(ledger.ExecutionRecord{
				Mode:          string(cfg.Mode),
				OrderID:       "PAPER-" + clientOrderID[:8],
				ClientOrderID: clientOrderID,
				Ticker:        mkt.Ticker,
				Side:          side,
				BookSide:      bookSide,
				Style:         "TAKER",
				Qty:           qty,
				Price:         fillPx,
				MarginUsedUSD: marginReq,
				Leverage:      effLev,
				FeeUSD:        fee,
				AIConfidence:  aiConf,
				AIReason:      aiReason,
				TriggerReason: triggerReason,
			})
			if err != nil {
				return err
			}
			e.mu.Lock()
			e.lastEntryAt = time.Now()
			e.mu.Unlock()
			e.addLog("TRADE", fmt.Sprintf("[PAPER] OPEN %s %.2f %s @ $%.4f (notional $%.2f, margin $%.2f @ %.1fx, fee $%.4f) | %s",
				side, qty, mkt.Ticker, fillPx, qty*fillPx, marginReq, effLev, fee, triggerReason))
			return nil
		}

		// Queue simulated resting MAKER order
		po := &PendingOrder{
			OrderID:       "PAPER-MKR-" + clientOrderID[:8],
			ClientOrderID: clientOrderID,
			Mode:          string(cfg.Mode),
			Ticker:        mkt.Ticker,
			Side:          side,
			BookSide:      bookSide,
			Action:        "OPEN",
			Qty:           qty,
			Price:         price,
			Leverage:      effLev,
			PlacedAt:      time.Now().UTC(),
			ExpiresAt:     time.Now().UTC().Add(time.Duration(cfg.MakerOrderTTLSec) * time.Second),
			AIConfidence:  aiConf,
			AIReason:      aiReason,
			TriggerReason: triggerReason,
		}
		e.mu.Lock()
		e.pendingOrders[po.OrderID] = po
		e.lastEntryAt = time.Now()
		e.mu.Unlock()
		e.addLog("TRADE", fmt.Sprintf("[PAPER] Resting MAKER %s %.2f %s @ $%.4f (TTL %ds, fee %.1f bps)", side, qty, mkt.Ticker, price, cfg.MakerOrderTTLSec, makerBps))
		return nil
	}

	// DEMO or LIVE Perps execution via POST /trade-api/v2/margin/orders
	tif := "immediate_or_cancel"
	postOnly := false
	var expTS int64
	if isMaker {
		tif = "good_till_canceled"
		postOnly = true
		expTS = time.Now().Add(time.Duration(cfg.MakerOrderTTLSec) * time.Second).Unix()
	}

	orderReq := &kalshi.CreateMarginOrderRequest{
		ClientOrderID:           clientOrderID,
		Ticker:                  mkt.Ticker,
		Side:                    bookSide,
		Count:                   kalshi.FormatCount(qty),
		Price:                   kalshi.FormatPriceForTick(price, mkt.TickSize),
		TimeInForce:             tif,
		SelfTradePreventionType: "taker_at_cross",
		PostOnly:                postOnly,
		CancelOrderOnPause:      true,
		ReduceOnly:              false,
		ExpirationTime:          expTS,
		MarketVersion:           mkt.MarketVersion,
	}
	if cfg.UseSubaccount > 0 {
		sub := cfg.UseSubaccount
		orderReq.Subaccount = &sub
	}

	resp, err := e.KalshiClient().CreateMarginOrder(ctx, orderReq)
	if err != nil {
		return fmt.Errorf("kalshi perps create order failed: %w", err)
	}

	filledQty := kalshi.ParseFloat(resp.FillCount)
	remQty := kalshi.ParseFloat(resp.RemainingCount)
	fillPx := kalshi.ParseFloat(resp.AverageFillPrice)
	if fillPx <= 0 {
		fillPx = price
	}
	avgFee := kalshi.ParseFloat(resp.AverageFeePaid)
	totalFee := math.Round(avgFee*filledQty*1000000) / 1000000
	if totalFee == 0 && filledQty > 0 {
		rate := takerBps
		if isMaker {
			rate = makerBps
		}
		totalFee = kalshi.EstimatePerpFeeUSD(filledQty, fillPx, rate)
	}

	if filledQty > 0 {
		_, _ = e.ledger.RecordOpen(ledger.ExecutionRecord{
			Mode:          string(cfg.Mode),
			OrderID:       resp.OrderID,
			ClientOrderID: resp.ClientOrderID,
			Ticker:        mkt.Ticker,
			Side:          side,
			BookSide:      bookSide,
			Style:         style,
			Qty:           filledQty,
			Price:         fillPx,
			Leverage:      effLev,
			FeeUSD:        totalFee,
			AIConfidence:  aiConf,
			AIReason:      aiReason,
			TriggerReason: triggerReason,
		})
		e.addLog("TRADE", fmt.Sprintf("[%s] FILLED OPEN %s %.2f %s @ $%.4f (fee $%.4f)",
			cfg.Mode, side, filledQty, mkt.Ticker, fillPx, totalFee))
	}

	if remQty > 0 && isMaker {
		po := &PendingOrder{
			OrderID:       resp.OrderID,
			ClientOrderID: resp.ClientOrderID,
			Mode:          string(cfg.Mode),
			Ticker:        mkt.Ticker,
			Side:          side,
			BookSide:      bookSide,
			Action:        "OPEN",
			Qty:           remQty,
			Price:         price,
			Leverage:      effLev,
			PlacedAt:      time.Now().UTC(),
			ExpiresAt:     time.Now().UTC().Add(time.Duration(cfg.MakerOrderTTLSec) * time.Second),
			AIConfidence:  aiConf,
			AIReason:      aiReason,
			TriggerReason: triggerReason,
		}
		e.mu.Lock()
		e.pendingOrders[po.OrderID] = po
		e.mu.Unlock()
		e.addLog("TRADE", fmt.Sprintf("[%s] Resting MAKER %s %.2f %s @ $%.4f (order %s)",
			cfg.Mode, side, remQty, mkt.Ticker, price, resp.OrderID))
	}

	e.mu.Lock()
	e.lastEntryAt = time.Now()
	e.mu.Unlock()
	return nil
}

func (e *Engine) executeExit(ctx context.Context, cfg config.Config, mkt *kalshi.PerpMarket, ob *kalshi.Orderbook, pos *ledger.OpenPosition, targetPrice float64, useTaker bool, reason string) error {
	tickSize := "0.0001"
	mktVersion := 0
	if mkt != nil {
		if mkt.TickSize != "" {
			tickSize = mkt.TickSize
		}
		mktVersion = mkt.MarketVersion
	}
	price := kalshi.SnapTick(targetPrice, tickSize)

	// Closing LONG -> side="ask" (sell); Closing SHORT -> side="bid" (buy)
	bookSide := "ask"
	if pos.Side == "SHORT" {
		bookSide = "bid"
	}

	clientOrderID := kalshi.NewClientOrderID()
	makerBps, takerBps := e.feeRatesBps(cfg, pos.Ticker)

	if cfg.Mode == config.ModePaper {
		rate := takerBps
		if !useTaker {
			rate = makerBps
		}
		fee := kalshi.EstimatePerpFeeUSD(pos.Qty, price, rate)
		closed, err := e.ledger.RecordClose(ledger.ExecutionRecord{
			Mode:          string(cfg.Mode),
			OrderID:       "PAPER-EXIT-" + clientOrderID[:8],
			ClientOrderID: clientOrderID,
			Ticker:        pos.Ticker,
			Side:          pos.Side,
			BookSide:      bookSide,
			Style:         styleStr(useTaker),
			Qty:           pos.Qty,
			Price:         price,
			FeeUSD:        fee,
			TriggerReason: reason,
		})
		if err != nil {
			return err
		}
		e.addLog("TRADE", fmt.Sprintf("[PAPER] CLOSE %s %.2f %s @ $%.4f (%+.1f bps) | %s Net $%+.4f (fees $%.4f) | %s",
			pos.Side, closed.Qty, pos.Ticker, price, closed.MoveBps, closed.Result, closed.NetPnLUSD, closed.TotalFeesUSD, reason))
		return nil
	}

	// DEMO / LIVE reduce_only IOC Perps exit via POST /margin/orders
	// Give generous slippage cushion (max 5 ticks or 15 bps) on IOC exits so stops/time-stops always fill immediately
	tick := kalshi.ParseFloat(tickSize)
	cushion := math.Max(tick*5, price*0.0015)
	limitPx := price
	if bookSide == "ask" {
		limitPx = kalshi.SnapTick(math.Max(tick, price-cushion), tickSize)
	} else {
		limitPx = kalshi.SnapTick(price+cushion, tickSize)
	}

	orderReq := &kalshi.CreateMarginOrderRequest{
		ClientOrderID:           clientOrderID,
		Ticker:                  pos.Ticker,
		Side:                    bookSide,
		Count:                   kalshi.FormatCount(pos.Qty),
		Price:                   kalshi.FormatPriceForTick(limitPx, tickSize),
		TimeInForce:             "immediate_or_cancel",
		SelfTradePreventionType: "taker_at_cross",
		PostOnly:                false,
		CancelOrderOnPause:      true,
		ReduceOnly:              true,
		MarketVersion:           mktVersion,
	}
	if cfg.UseSubaccount > 0 {
		sub := cfg.UseSubaccount
		orderReq.Subaccount = &sub
	}
	resp, err := e.KalshiClient().CreateMarginOrder(ctx, orderReq)
	if err != nil {
		// Check if position was already closed/liquidated externally on Kalshi so local ledger never gets stuck
		if livePosList, pErr := e.KalshiClient().GetMarginPositions(ctx, pos.Ticker); pErr == nil {
			var liveQty float64
			for _, lp := range livePosList {
				if strings.EqualFold(lp.MarketTicker, pos.Ticker) {
					liveQty += math.Abs(kalshi.ParseFloat(lp.Position))
				}
			}
			if liveQty < 0.0001 {
				_, _ = e.ledger.RecordClose(ledger.ExecutionRecord{
					Mode:          string(cfg.Mode),
					OrderID:       "SYNC-FLAT-" + clientOrderID[:8],
					ClientOrderID: clientOrderID,
					Ticker:        pos.Ticker,
					Side:          pos.Side,
					BookSide:      bookSide,
					Style:         "SYNC",
					Qty:           pos.Qty,
					Price:         price,
					FeeUSD:        0,
					TriggerReason: "Reconciled: already flat on Kalshi (" + reason + ")",
				})
				e.addLog("WARN", fmt.Sprintf("[%s] Position %s was already flat on Kalshi — reconciled local ledger.", cfg.Mode, pos.Ticker))
				return nil
			}
		}
		return fmt.Errorf("kalshi perps exit order failed: %w", err)
	}
	filledQty := kalshi.ParseFloat(resp.FillCount)
	if filledQty <= 0 {
		return fmt.Errorf("perps exit IOC order unfilled at $%.4f (will retry next tick)", limitPx)
	}
	fillPx := kalshi.ParseFloat(resp.AverageFillPrice)
	if fillPx <= 0 {
		fillPx = price
	}
	avgFee := kalshi.ParseFloat(resp.AverageFeePaid)
	totalFee := math.Round(avgFee*filledQty*1000000) / 1000000
	if totalFee == 0 {
		totalFee = kalshi.EstimatePerpFeeUSD(filledQty, fillPx, takerBps)
	}
	closed, err := e.ledger.RecordClose(ledger.ExecutionRecord{
		Mode:          string(cfg.Mode),
		OrderID:       resp.OrderID,
		ClientOrderID: resp.ClientOrderID,
		Ticker:        pos.Ticker,
		Side:          pos.Side,
		BookSide:      bookSide,
		Style:         "TAKER",
		Qty:           filledQty,
		Price:         fillPx,
		FeeUSD:        totalFee,
		TriggerReason: reason,
	})
	if err != nil {
		return err
	}
	e.addLog("TRADE", fmt.Sprintf("[%s] CLOSE %s %.2f %s @ $%.4f (%+.1f bps) | %s Net $%+.4f (fees $%.4f) | %s",
		cfg.Mode, pos.Side, closed.Qty, pos.Ticker, fillPx, closed.MoveBps, closed.Result, closed.NetPnLUSD, closed.TotalFeesUSD, reason))
	return nil
}

func (e *Engine) reconcilePendingOrders(ctx context.Context, cfg config.Config, ob *kalshi.Orderbook, makerBps float64) {
	e.mu.Lock()
	if len(e.pendingOrders) == 0 {
		e.mu.Unlock()
		return
	}
	orders := make([]*PendingOrder, 0, len(e.pendingOrders))
	for _, po := range e.pendingOrders {
		orders = append(orders, po)
	}
	e.mu.Unlock()

	now := time.Now().UTC()
	for _, po := range orders {
		if po.Ticker != ob.Ticker {
			continue
		}
		if po.Mode == "PAPER" {
			filled := false
			if po.Side == "LONG" && ob.BestAsk > 0 && ob.BestAsk <= po.Price {
				filled = true
			} else if po.Side == "SHORT" && ob.BestBid > 0 && ob.BestBid >= po.Price {
				filled = true
			}
			if filled {
				fee := kalshi.EstimatePerpFeeUSD(po.Qty, po.Price, makerBps)
				_, err := e.ledger.RecordOpen(ledger.ExecutionRecord{
					Mode:          po.Mode,
					OrderID:       po.OrderID,
					ClientOrderID: po.ClientOrderID,
					Ticker:        po.Ticker,
					Side:          po.Side,
					BookSide:      po.BookSide,
					Style:         "MAKER",
					Qty:           po.Qty,
					Price:         po.Price,
					Leverage:      po.Leverage,
					FeeUSD:        fee,
					AIConfidence:  po.AIConfidence,
					AIReason:      po.AIReason,
					TriggerReason: po.TriggerReason,
				})
				e.mu.Lock()
				delete(e.pendingOrders, po.OrderID)
				e.mu.Unlock()
				if err == nil {
					e.addLog("TRADE", fmt.Sprintf("[PAPER] MAKER FILLED %s %.2f %s @ $%.4f (fee $%.4f)",
						po.Side, po.Qty, po.Ticker, po.Price, fee))
				}
				continue
			}
			if now.After(po.ExpiresAt) {
				e.mu.Lock()
				delete(e.pendingOrders, po.OrderID)
				e.mu.Unlock()
				e.addLog("INFO", fmt.Sprintf("[PAPER] Resting maker order %s expired unfilled", po.OrderID))
			}
			continue
		}

		if now.After(po.ExpiresAt) {
			_, _ = e.KalshiClient().CancelMarginOrder(ctx, po.OrderID)
			e.mu.Lock()
			delete(e.pendingOrders, po.OrderID)
			e.mu.Unlock()
			e.addLog("INFO", fmt.Sprintf("[%s] Cancelled expired Perps maker order %s", po.Mode, po.OrderID))
			if fills, err := e.KalshiClient().GetMarginFills(ctx, po.Ticker, 10); err == nil {
				for _, f := range fills {
					if f.OrderID == po.OrderID {
						fQty := kalshi.ParseFloat(f.Count)
						fPx := kalshi.ParseFloat(f.Price)
						fFee := kalshi.ParseFloat(f.Fee)
						if fQty > 0 {
							_, _ = e.ledger.RecordOpen(ledger.ExecutionRecord{
								Mode:          po.Mode,
								OrderID:       po.OrderID,
								ClientOrderID: po.ClientOrderID,
								Ticker:        po.Ticker,
								Side:          po.Side,
								BookSide:      po.BookSide,
								Style:         "MAKER",
								Qty:           fQty,
								Price:         fPx,
								Leverage:      po.Leverage,
								FeeUSD:        fFee,
								AIConfidence:  po.AIConfidence,
								AIReason:      po.AIReason,
								TriggerReason: po.TriggerReason,
							})
						}
					}
				}
			}
		}
	}
}

func (e *Engine) hasPendingOrderFor(ticker string) bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	for _, po := range e.pendingOrders {
		if po.Ticker == ticker {
			return true
		}
	}
	return false
}

func (e *Engine) isAuthConfigured() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.kalshiClient != nil && e.kalshiClient.Signer != nil
}

func (e *Engine) currentStats(cfg config.Config) ledger.PerformanceStats {
	e.mu.RLock()
	liveCash := -1.0
	liveEq := -1.0
	if cfg.Mode != config.ModePaper && e.liveBalanceReady {
		liveCash = e.liveCashUSD
		liveEq = e.liveEquityUSD
	}
	e.mu.RUnlock()
	return e.ledger.Stats(string(cfg.Mode), cfg.StartingBankrollUSD, liveCash, liveEq)
}

// Snapshot builds a complete JSON-ready UI state snapshot.
func (e *Engine) Snapshot() StateSnapshot {
	cfg := e.cfgStore.Get()
	e.mu.RLock()
	pending := make([]PendingOrder, 0, len(e.pendingOrders))
	for _, po := range e.pendingOrders {
		pending = append(pending, *po)
	}
	aiHist := make([]ollama.Decision, len(e.aiHistory))
	copy(aiHist, e.aiHistory)
	logs := make([]LogEntry, len(e.logs))
	copy(logs, e.logs)
	livePos := make([]kalshi.MarginPosition, len(e.livePositions))
	copy(livePos, e.livePositions)
	models := make([]ollama.ModelInfo, len(e.ollamaModels))
	copy(models, e.ollamaModels)
	trades := make([]kalshi.PerpTrade, len(e.recentTrades))
	copy(trades, e.recentTrades)

	liveCash := -1.0
	liveEq := -1.0
	if cfg.Mode != config.ModePaper && e.liveBalanceReady {
		liveCash = e.liveCashUSD
		liveEq = e.liveEquityUSD
	}

	snap := StateSnapshot{
		Running:            e.running,
		BotStatus:          e.botStatus,
		PipelineNote:       e.pipelineNote,
		HaltedReason:       e.haltedReason,
		TickSeq:            e.tickSeq,
		LastPollError:      e.lastPollError,
		LastOllamaError:    e.lastOllamaError,
		Mode:               cfg.Mode,
		StrategyMode:       cfg.StrategyMode,
		SignalThreshold:    cfg.SignalThreshold,
		TakeProfitBps:      cfg.TakeProfitBps,
		StopLossBps:        cfg.StopLossBps,
		TrailingStopBps:    cfg.TrailingStopBps,
		MaxHoldSeconds:     cfg.MaxHoldSeconds,
		ActiveOllamaModel:  cfg.OllamaModel,
		ActiveTicker:       cfg.ActiveTicker,
		Market:             e.activeMarket,
		Orderbook:          e.activeBook,
		RecentTrades:       trades,
		Microstructure:     e.lastSnap,
		PriceTicks:         e.tracker.Ticks(),
		LastQuantSignal:    e.lastQuant,
		LastAIDecision:     e.lastAI,
		AIDecisionHistory:  aiHist,
		AIThinking:         e.aiThinking.Load(),
		OllamaConnected:    e.ollamaConnected,
		OllamaModels:       models,
		KalshiAuthOK:       e.kalshiAuthOK,
		KalshiKeyAlgo:      e.kalshiKeyAlgo,
		LiveCashUSD:        e.liveCashUSD,
		LiveEquityUSD:      e.liveEquityUSD,
		LiveMaintMarginUSD: e.liveMaintMarginUSD,
		LivePositions:      livePos,
		LiveRisk:           e.liveRisk,
		PendingOrders:      pending,
		Logs:               logs,
		UpdatedAt:          time.Now().UTC(),
	}
	e.mu.RUnlock()

	snap.OpenPositions = e.ledger.OpenPositions(string(cfg.Mode))
	snap.Stats = e.ledger.Stats(string(cfg.Mode), cfg.StartingBankrollUSD, liveCash, liveEq)
	snap.RecentClosedTrades = e.ledger.RecentClosedTrades(string(cfg.Mode), 100)
	snap.RecentExecutions = e.ledger.RecentExecutions(string(cfg.Mode), 100)
	return snap
}

// Subscribe registers an SSE subscriber channel for live UI updates.
func (e *Engine) Subscribe() chan []byte {
	ch := make(chan []byte, 8)
	e.subMu.Lock()
	e.subscribers[ch] = struct{}{}
	e.subMu.Unlock()
	return ch
}

// Unsubscribe removes an SSE subscriber channel.
func (e *Engine) Unsubscribe(ch chan []byte) {
	e.subMu.Lock()
	delete(e.subscribers, ch)
	close(ch)
	e.subMu.Unlock()
}

func (e *Engine) broadcast() {
	e.subMu.Lock()
	if len(e.subscribers) == 0 {
		e.subMu.Unlock()
		return
	}
	e.subMu.Unlock()

	payload, err := json.Marshal(e.Snapshot())
	if err != nil {
		return
	}

	e.subMu.Lock()
	for ch := range e.subscribers {
		select {
		case ch <- payload:
		default:
		}
	}
	e.subMu.Unlock()
}

func (e *Engine) addLog(level, msg string) {
	e.mu.Lock()
	e.logs = append([]LogEntry{{
		Timestamp: time.Now().UTC(),
		Level:     level,
		Message:   msg,
	}}, e.logs...)
	if len(e.logs) > 150 {
		e.logs = e.logs[:150]
	}
	e.mu.Unlock()
}

func styleStr(useTaker bool) string {
	if useTaker {
		return "TAKER"
	}
	return "MAKER"
}

func maxInt(a, b int) int {
	if a > b {
		return a
	}
	return b
}
