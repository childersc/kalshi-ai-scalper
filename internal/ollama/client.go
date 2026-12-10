package ollama

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"regexp"
	"strings"
	"time"
)

// ModelInfo describes a locally installed Ollama model from GET /api/tags.
type ModelInfo struct {
	Name       string `json:"name"`
	Size       int64  `json:"size"`
	ModifiedAt string `json:"modified_at"`
}

// Decision represents a structured Perps scalping decision returned by local Ollama.
type Decision struct {
	Action        string  `json:"action"`          // LONG | SHORT | EXIT | HOLD
	Confidence    float64 `json:"confidence"`      // 0.0 - 1.0
	EntryStyle    string  `json:"entry_style"`     // MAKER | TAKER
	TargetPrice   float64 `json:"target_price"`    // Dollars per contract
	TakeProfitBps float64 `json:"take_profit_bps"` // Optional override
	StopLossBps   float64 `json:"stop_loss_bps"`   // Optional override
	Reasoning     string  `json:"reasoning"`
	Model         string  `json:"model"`
	LatencyMs     int64   `json:"latency_ms"`
	RawResponse   string  `json:"raw_response,omitempty"`
	Timestamp     string  `json:"timestamp"`
}

// PromptContext holds the compact real-time Perps microstructure snapshot sent to Ollama.
type PromptContext struct {
	Ticker            string
	Title             string
	AssetClass        string
	Leverage          float64
	BestBid           float64
	BestAsk           float64
	MidPrice          float64
	ReferencePrice    float64
	BasisBps          float64
	SpreadBps         float64
	OBI               float64
	TapeDelta         float64
	EMAFast           float64
	EMASlow           float64
	EMADiffBps        float64
	RSI14             float64
	ZScore            float64
	VolatilityBps     float64
	MakerRTFeeBps     float64
	TakerRTFeeBps     float64
	TopBids           string
	TopAsks           string
	RecentTape        string
	QuantSuggestion   string
	QuantScore        float64
	QuantReason       string
	HasPosition       bool
	PositionSide      string // LONG | SHORT
	PositionQty       float64
	PositionEntry     float64
	PositionUnrealUSD float64
	PositionPnLBps    float64
	PositionHoldSec   float64
	AvailableCashUSD  float64
	MaxMarginUSD      float64
	DefaultTPBps      float64
	DefaultSLBps      float64
	RecentWinRatePct  float64
	ConsecutiveLosses int
}

// Client talks to a locally running Ollama HTTP server.
type Client struct {
	BaseURL    string
	HTTPClient *http.Client
}

// NewClient creates a local Ollama client.
func NewClient(baseURL string, timeout time.Duration) *Client {
	baseURL = strings.TrimRight(strings.TrimSpace(baseURL), "/")
	if baseURL == "" {
		baseURL = "http://127.0.0.1:11434"
	}
	if timeout <= 0 {
		timeout = 25 * time.Second
	}
	return &Client{
		BaseURL: baseURL,
		HTTPClient: &http.Client{
			Timeout: timeout,
		},
	}
}

// ListModels fetches all locally installed models from Ollama (/api/tags).
func (c *Client) ListModels(ctx context.Context) ([]ModelInfo, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.BaseURL+"/api/tags", nil)
	if err != nil {
		return nil, err
	}
	resp, err := c.HTTPClient.Do(req)
	if err != nil {
		return nil, fmt.Errorf("cannot reach local Ollama at %s: %w", c.BaseURL, err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("ollama /api/tags HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(body)))
	}
	var parsed struct {
		Models []ModelInfo `json:"models"`
	}
	if err := json.Unmarshal(body, &parsed); err != nil {
		return nil, err
	}
	return parsed.Models, nil
}

// DecideScalp prompts the local Ollama model for a strict JSON Perps scalping decision.
func (c *Client) DecideScalp(ctx context.Context, model string, temperature float64, p PromptContext) (*Decision, error) {
	if strings.TrimSpace(model) == "" {
		return nil, errors.New("ollama model is not selected")
	}

	systemPrompt := `You are a disciplined quantitative perpetual-futures scalper trading on the Kalshi Perps (Margin) exchange.
Your mission is to protect a small $12 margin account and only take high-probability, fee-aware micro-scalps.
Rules:
1. Always beat round-trip fees! Maker entries cost ~2 bps, taker exits cost ~12 bps (total ~14 bps maker+taker, or ~24 bps taker+taker).
2. Prefer HOLD unless orderbook imbalance (OBI), aggressive tape delta, EMA momentum, and basis vs reference price align cleanly.
3. If already in a position, output EXIT if momentum/orderflow sharply reverses against the position, or HOLD to let TP/SL/trailing stops execute. Never pyramid.
4. Output ONLY a single valid JSON object with exact keys:
{"action":"LONG|SHORT|EXIT|HOLD","confidence":0.0,"entry_style":"MAKER|TAKER","target_price":0.0,"take_profit_bps":35,"stop_loss_bps":22,"reasoning":"1-2 concise sentences"}`

	posLine := "FLAT (no open position)"
	if p.HasPosition {
		posLine = fmt.Sprintf("OPEN %s | qty=%.2f | entry=$%.4f | unreal=$%+.4f (%+.1f bps) | hold=%.0fs",
			p.PositionSide, p.PositionQty, p.PositionEntry, p.PositionUnrealUSD, p.PositionPnLBps, p.PositionHoldSec)
	}

	userPrompt := fmt.Sprintf(`PERP MARKET: %s (%s | %s | est leverage %.1fx)
BOOK: bid=$%.4f | ask=$%.4f | mid=$%.4f | spread=%.2f bps | ref_price=$%.4f | basis=%+.2f bps
TOP_BIDS: %s
TOP_ASKS: %s
RECENT_TAPE: %s
SIGNALS: OBI=%+.2f (-1=sell,+1=buy) | TapeDelta=%+.2f | EMA_diff=%+.2f bps | RSI14=%.1f | ZScore=%+.2f | Vol=%.2f bps
FEES: maker_rt=%.1f bps | taker_rt=%.1f bps
QUANT_PREFILTER: %s (score=%+.2f) - %s
POSITION: %s
RISK: cash=$%.2f | max_margin=$%.2f | default_TP=%.0f bps | default_SL=%.0f bps | win_rate=%.1f%% | consec_losses=%d

Return your JSON decision now.`,
		p.Ticker, p.Title, p.AssetClass, p.Leverage,
		p.BestBid, p.BestAsk, p.MidPrice, p.SpreadBps, p.ReferencePrice, p.BasisBps,
		p.TopBids, p.TopAsks, p.RecentTape,
		p.OBI, p.TapeDelta, p.EMADiffBps, p.RSI14, p.ZScore, p.VolatilityBps,
		p.MakerRTFeeBps, p.TakerRTFeeBps,
		p.QuantSuggestion, p.QuantScore, p.QuantReason,
		posLine,
		p.AvailableCashUSD, p.MaxMarginUSD, p.DefaultTPBps, p.DefaultSLBps,
		p.RecentWinRatePct, p.ConsecutiveLosses,
	)

	payload := map[string]any{
		"model":  model,
		"stream": false,
		"format": "json",
		"options": map[string]any{
			"temperature": temperature,
			"num_predict": 256,
		},
		"messages": []map[string]string{
			{"role": "system", "content": systemPrompt},
			{"role": "user", "content": userPrompt},
		},
	}

	rawReq, err := json.Marshal(payload)
	if err != nil {
		return nil, err
	}

	start := time.Now()
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.BaseURL+"/api/chat", bytes.NewReader(rawReq))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")

	resp, err := c.HTTPClient.Do(req)
	if err != nil {
		return nil, fmt.Errorf("ollama chat failed: %w", err)
	}
	defer resp.Body.Close()

	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("ollama /api/chat HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(body)))
	}

	var chatResp struct {
		Message struct {
			Content string `json:"content"`
		} `json:"message"`
		Response string `json:"response"`
	}
	if err := json.Unmarshal(body, &chatResp); err != nil {
		return nil, fmt.Errorf("decode ollama envelope: %w", err)
	}
	content := strings.TrimSpace(chatResp.Message.Content)
	if content == "" {
		content = strings.TrimSpace(chatResp.Response)
	}

	dec, err := ParseDecisionJSON(content)
	if err != nil {
		return nil, fmt.Errorf("parse ollama decision: %w (raw: %s)", err, truncate(content, 200))
	}
	dec.Model = model
	dec.LatencyMs = time.Since(start).Milliseconds()
	dec.RawResponse = truncate(content, 500)
	dec.Timestamp = time.Now().UTC().Format(time.RFC3339)
	return dec, nil
}

var thinkTagRE = regexp.MustCompile(`(?s)<think>.*?</think>`)

// ParseDecisionJSON extracts and normalizes the JSON decision even if wrapped in <think> or ```json blocks.
func ParseDecisionJSON(raw string) (*Decision, error) {
	cleaned := thinkTagRE.ReplaceAllString(raw, "")
	cleaned = strings.TrimSpace(cleaned)
	cleaned = strings.TrimPrefix(cleaned, "```json")
	cleaned = strings.TrimPrefix(cleaned, "```")
	cleaned = strings.TrimSuffix(cleaned, "```")
	cleaned = strings.TrimSpace(cleaned)

	start := strings.IndexByte(cleaned, '{')
	end := strings.LastIndexByte(cleaned, '}')
	if start < 0 || end <= start {
		return nil, errors.New("no JSON object found in model output")
	}
	jsonSlice := cleaned[start : end+1]

	var dec Decision
	if err := json.Unmarshal([]byte(jsonSlice), &dec); err != nil {
		return nil, err
	}

	dec.Action = strings.ToUpper(strings.TrimSpace(dec.Action))
	switch dec.Action {
	case "LONG", "SHORT", "EXIT", "HOLD":
	case "BUY", "BID", "BUY_YES":
		dec.Action = "LONG"
	case "SELL", "ASK", "BUY_NO":
		dec.Action = "SHORT"
	case "CLOSE", "FLATTEN":
		dec.Action = "EXIT"
	default:
		dec.Action = "HOLD"
	}

	if dec.Confidence < 0 {
		dec.Confidence = 0
	}
	if dec.Confidence > 1 {
		if dec.Confidence <= 100 {
			dec.Confidence = dec.Confidence / 100.0
		} else {
			dec.Confidence = 1
		}
	}

	dec.EntryStyle = strings.ToUpper(strings.TrimSpace(dec.EntryStyle))
	if dec.EntryStyle != "MAKER" && dec.EntryStyle != "TAKER" {
		dec.EntryStyle = "MAKER"
	}

	return &dec, nil
}

func truncate(s string, max int) string {
	if len(s) <= max {
		return s
	}
	return s[:max] + "..."
}
