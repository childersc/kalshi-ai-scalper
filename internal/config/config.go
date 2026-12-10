package config

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
)

// ExecutionMode defines how orders are executed.
type ExecutionMode string

const (
	ModePaper ExecutionMode = "PAPER" // Live Kalshi Perps data + simulated local margin fills
	ModeDemo  ExecutionMode = "DEMO"  // Kalshi Demo Perps API (mock funds)
	ModeLive  ExecutionMode = "LIVE"  // Kalshi Production Perps API (real money)
)

// StrategyMode defines how the quant engine and local Ollama interact.
type StrategyMode string

const (
	StrategyHybridAI     StrategyMode = "HYBRID_AI"     // Quant setup detection + Ollama confirmation
	StrategyAIAutonomous StrategyMode = "AI_AUTONOMOUS" // Ollama drives decisions every AI interval
	StrategyQuantOnly    StrategyMode = "QUANT_ONLY"    // Pure deterministic microstructure scalper
)

// Config holds all persistent settings for the Kalshi Perps AI Scalper.
type Config struct {
	// Server & UI
	ListenAddr string `json:"listen_addr"`
	AutoOpenUI bool   `json:"auto_open_ui"`
	DataDir    string `json:"data_dir"`

	// Kalshi Perps API Credentials & Environment
	Mode              ExecutionMode `json:"mode"`
	KalshiAPIKeyID    string        `json:"kalshi_api_key_id"`
	KalshiPrivKeyPath string        `json:"kalshi_private_key_path"`
	KalshiPrivKeyPEM  string        `json:"kalshi_private_key_pem"`
	KalshiProdBaseURL string        `json:"kalshi_prod_base_url"`
	KalshiDemoBaseURL string        `json:"kalshi_demo_base_url"`
	UseSubaccount     int           `json:"use_subaccount"`

	// Local Ollama Settings
	OllamaURL         string  `json:"ollama_url"`
	OllamaModel       string  `json:"ollama_model"`
	OllamaTimeoutSec  int     `json:"ollama_timeout_sec"`
	OllamaTemperature float64 `json:"ollama_temperature"`
	AICallIntervalSec int     `json:"ai_call_interval_sec"`
	MinAIConfidence   float64 `json:"min_ai_confidence"`

	// Perps Instrument Selection
	ActiveTicker   string `json:"active_ticker"`
	PollIntervalMs int    `json:"poll_interval_ms"`

	// Perps Scalping Strategy Parameters (in basis points: 100 bps = 1.00%)
	StrategyMode       StrategyMode `json:"strategy_mode"`
	SignalThreshold    float64      `json:"signal_threshold"`     // Composite quant score trigger (0.10 active, 0.16 balanced, 0.28 conservative)
	PreferMakerOrders  bool         `json:"prefer_maker_orders"`
	MakerOrderTTLSec   int          `json:"maker_order_ttl_sec"`
	TakeProfitBps      float64      `json:"take_profit_bps"`      // e.g. 35 bps (+0.35%)
	StopLossBps        float64      `json:"stop_loss_bps"`        // e.g. 22 bps (-0.22%)
	TrailingStopBps    float64      `json:"trailing_stop_bps"`    // e.g. 15 bps (0 = disabled)
	MaxHoldSeconds     int          `json:"max_hold_seconds"`     // Time-stop for flat scalps
	MinNetEdgeBps      float64      `json:"min_net_edge_bps"`     // Min expected TP edge above round-trip fees
	MaxSpreadBps       float64      `json:"max_spread_bps"`       // Skip wide spreads
	CooldownSeconds    int          `json:"cooldown_seconds"`     // Min seconds between entries
	DefaultMakerFeeBps float64      `json:"default_maker_fee_bps"` // Tier 0 Kalshi Perps maker (~2-5 bps)
	DefaultTakerFeeBps float64      `json:"default_taker_fee_bps"` // Tier 0 Kalshi Perps taker (12 bps)

	// $12 Micro-Bankroll Margin Risk Guardrails
	StartingBankrollUSD  float64 `json:"starting_bankroll_usd"`
	MaxMarginPerTradeUSD float64 `json:"max_margin_per_trade_usd"` // Max collateral per trade
	MaxTotalMarginUSD    float64 `json:"max_total_margin_usd"`     // Max collateral locked across positions
	MaxLeverage          float64 `json:"max_leverage"`             // Caps effective leverage <= market leverage
	MaxDailyLossUSD      float64 `json:"max_daily_loss_usd"`       // Daily circuit breaker
	MaxConsecutiveLosses int     `json:"max_consecutive_losses"`
}

// DefaultConfig returns safe, $12-bankroll-tuned Kalshi Perps defaults.
func DefaultConfig(dataDir string) *Config {
	return &Config{
		ListenAddr: "127.0.0.1:8787",
		AutoOpenUI: true,
		DataDir:    dataDir,

		Mode:              ModePaper,
		KalshiProdBaseURL: "https://external-api.kalshi.com/trade-api/v2",
		KalshiDemoBaseURL: "https://external-api.demo.kalshi.co/trade-api/v2",
		UseSubaccount:     0,

		OllamaURL:         "http://127.0.0.1:11434",
		OllamaModel:       "llama3.2",
		OllamaTimeoutSec:  45,
		OllamaTemperature: 0.1,
		AICallIntervalSec: 5,
		MinAIConfidence:   0.52,

		ActiveTicker:   "KXBTCPERP",
		PollIntervalMs: 400,

		StrategyMode:       StrategyHybridAI,
		SignalThreshold:    0.14,
		PreferMakerOrders:  false, // Instant taker IOC fills by default for fast scalping (toggle Maker in Settings/Preset)
		MakerOrderTTLSec:   6,
		TakeProfitBps:      25.0,
		StopLossBps:        18.0,
		TrailingStopBps:    10.0,
		MaxHoldSeconds:     60,
		MinNetEdgeBps:      0.0,
		MaxSpreadBps:       15.0,
		CooldownSeconds:    3,
		DefaultMakerFeeBps: 2.0,
		DefaultTakerFeeBps: 12.0,

		StartingBankrollUSD:  12.00,
		MaxMarginPerTradeUSD: 4.00,
		MaxTotalMarginUSD:    8.00,
		MaxLeverage:          3.0,
		MaxDailyLossUSD:      3.00,
		MaxConsecutiveLosses: 3,
	}
}

// Sanitize enforces safe bounds on config fields.
func (c *Config) Sanitize() {
	if c.ListenAddr == "" {
		c.ListenAddr = "127.0.0.1:8787"
	}
	if c.KalshiProdBaseURL == "" {
		c.KalshiProdBaseURL = "https://external-api.kalshi.com/trade-api/v2"
	}
	if c.KalshiDemoBaseURL == "" {
		c.KalshiDemoBaseURL = "https://external-api.demo.kalshi.co/trade-api/v2"
	}
	if c.OllamaURL == "" {
		c.OllamaURL = "http://127.0.0.1:11434"
	}
	if c.OllamaTimeoutSec < 5 {
		c.OllamaTimeoutSec = 45
	}
	if c.AICallIntervalSec < 2 {
		c.AICallIntervalSec = 2
	}
	if c.PollIntervalMs < 250 {
		c.PollIntervalMs = 250
	}
	c.ActiveTicker = strings.ToUpper(strings.TrimSpace(c.ActiveTicker))
	// Auto-migrate legacy non-Perps event tickers (e.g. KXBTC15M-...) to KXBTCPERP so /margin/markets never 404s.
	if c.ActiveTicker == "" || !strings.Contains(c.ActiveTicker, "PERP") {
		c.ActiveTicker = "KXBTCPERP"
	}
	if c.StartingBankrollUSD <= 0 {
		c.StartingBankrollUSD = 12.0
	}
	if c.MaxMarginPerTradeUSD <= 0 {
		c.MaxMarginPerTradeUSD = 4.0
	}
	if c.MaxTotalMarginUSD <= 0 {
		c.MaxTotalMarginUSD = 8.0
	}
	if c.MaxLeverage < 1.0 {
		c.MaxLeverage = 1.0
	}
	if c.MaxLeverage > 20.0 {
		c.MaxLeverage = 20.0
	}
	if c.MaxDailyLossUSD <= 0 {
		c.MaxDailyLossUSD = 3.0
	}
	if c.TakeProfitBps < 2 {
		c.TakeProfitBps = 25.0
	}
	if c.StopLossBps < 2 {
		c.StopLossBps = 18.0
	}
	if c.MaxSpreadBps < 1 {
		c.MaxSpreadBps = 15.0
	}
	if c.CooldownSeconds < 1 {
		c.CooldownSeconds = 1
	}
	if c.MaxHoldSeconds < 5 {
		c.MaxHoldSeconds = 15
	}
	if c.DefaultMakerFeeBps < 0 {
		c.DefaultMakerFeeBps = 2.0
	}
	if c.DefaultTakerFeeBps <= 0 {
		c.DefaultTakerFeeBps = 12.0
	}
	if c.MinAIConfidence < 0.1 || c.MinAIConfidence > 1.0 {
		c.MinAIConfidence = 0.52
	}
	if c.SignalThreshold < 0.05 || c.SignalThreshold > 0.80 {
		c.SignalThreshold = 0.14
	}
	if c.MakerOrderTTLSec < 2 {
		c.MakerOrderTTLSec = 6
	}
	if c.Mode != ModePaper && c.Mode != ModeDemo && c.Mode != ModeLive {
		c.Mode = ModePaper
	}
	if c.StrategyMode != StrategyHybridAI && c.StrategyMode != StrategyAIAutonomous && c.StrategyMode != StrategyQuantOnly {
		c.StrategyMode = StrategyHybridAI
	}
}

// EffectiveBaseURL returns the Kalshi base URL for the active execution mode.
// Paper mode pulls live production Perps market data (read-only public endpoints).
func (c *Config) EffectiveBaseURL() string {
	if c.Mode == ModeDemo {
		return c.KalshiDemoBaseURL
	}
	return c.KalshiProdBaseURL
}

// ResolvePrivateKeyPEM reads the private key from inline PEM or file path.
func (c *Config) ResolvePrivateKeyPEM() ([]byte, error) {
	if len(c.KalshiPrivKeyPEM) > 0 {
		return []byte(c.KalshiPrivKeyPEM), nil
	}
	if c.KalshiPrivKeyPath != "" {
		b, err := os.ReadFile(c.KalshiPrivKeyPath)
		if err != nil {
			return nil, err
		}
		return b, nil
	}
	return nil, errors.New("no Kalshi private key configured")
}

// Store manages thread-safe reading and writing of Config to disk.
type Store struct {
	mu   sync.RWMutex
	path string
	cfg  *Config
}

// NewStore loads or creates a config store at dataDir/config.json.
func NewStore(dataDir string) (*Store, error) {
	if err := os.MkdirAll(dataDir, 0o755); err != nil {
		return nil, err
	}
	path := filepath.Join(dataDir, "config.json")
	cfg := DefaultConfig(dataDir)
	if data, err := os.ReadFile(path); err == nil {
		if err := json.Unmarshal(data, cfg); err == nil {
			cfg.DataDir = dataDir
			cfg.Sanitize()
		}
	}
	s := &Store{path: path, cfg: cfg}
	_ = s.Save(cfg)
	return s, nil
}

// Get returns a copy of the current config.
func (s *Store) Get() Config {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return *s.cfg
}

// Save atomically persists updated config.
func (s *Store) Save(updated *Config) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	cp := *updated
	cp.DataDir = s.cfg.DataDir
	cp.Sanitize()
	s.cfg = &cp
	data, err := json.MarshalIndent(s.cfg, "", "  ")
	if err != nil {
		return err
	}
	tmp := s.path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, s.path)
}
