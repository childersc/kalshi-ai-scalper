package kalshi

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"time"
)

// Client interacts with Kalshi Perps (Margin) REST API v2 under /trade-api/v2/margin/*.
type Client struct {
	BaseURL    string
	HTTPClient *http.Client
	Signer     *Signer
}

// NewClient creates a Kalshi Perps REST client. Signer may be nil for public market data only.
func NewClient(baseURL string, signer *Signer) *Client {
	baseURL = strings.TrimRight(strings.TrimSpace(baseURL), "/")
	if baseURL == "" {
		baseURL = "https://external-api.kalshi.com/trade-api/v2"
	}
	return &Client{
		BaseURL: baseURL,
		HTTPClient: &http.Client{
			Timeout: 12 * time.Second,
		},
		Signer: signer,
	}
}

// NewClientOrderID returns a random UUIDv4 suitable for Kalshi client_order_id.
func NewClientOrderID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x",
		b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}

func (c *Client) doRequest(ctx context.Context, method, endpoint string, query url.Values, body any, auth bool, out any) error {
	if auth && c.Signer == nil {
		return errors.New("kalshi API key and private key are required for authenticated Perps requests")
	}

	fullURL := c.BaseURL + endpoint
	if len(query) > 0 {
		fullURL += "?" + query.Encode()
	}

	var rawBody []byte
	if body != nil {
		var err error
		rawBody, err = json.Marshal(body)
		if err != nil {
			return err
		}
	}

	var lastErr error
	for attempt := 0; attempt < 3; attempt++ {
		var reader io.Reader
		if rawBody != nil {
			reader = bytes.NewReader(rawBody)
		}
		req, err := http.NewRequestWithContext(ctx, method, fullURL, reader)
		if err != nil {
			return err
		}
		req.Header.Set("Accept", "application/json")
		req.Header.Set("User-Agent", "KalshiPerpsAIScalper/2.0")
		if rawBody != nil {
			req.Header.Set("Content-Type", "application/json")
		}
		if auth {
			if err := c.Signer.SignRequest(req); err != nil {
				return err
			}
		}

		resp, err := c.HTTPClient.Do(req)
		if err != nil {
			lastErr = err
			if attempt < 2 {
				time.Sleep(time.Duration(250*(attempt+1)) * time.Millisecond)
				continue
			}
			return err
		}

		respBytes, readErr := io.ReadAll(resp.Body)
		resp.Body.Close()
		if readErr != nil {
			return readErr
		}

		if resp.StatusCode == http.StatusTooManyRequests || resp.StatusCode >= 500 {
			lastErr = parseAPIError(resp.StatusCode, respBytes)
			if attempt < 2 {
				time.Sleep(time.Duration(350*(attempt+1)) * time.Millisecond)
				continue
			}
			return lastErr
		}

		if resp.StatusCode < 200 || resp.StatusCode >= 300 {
			return parseAPIError(resp.StatusCode, respBytes)
		}

		if out != nil && len(respBytes) > 0 {
			if err := json.Unmarshal(respBytes, out); err != nil {
				return fmt.Errorf("decode %s %s: %w", method, endpoint, err)
			}
		}
		return nil
	}
	return lastErr
}

func parseAPIError(status int, body []byte) error {
	apiErr := &APIError{StatusCode: status, RawBody: strings.TrimSpace(string(body))}
	var wrapped struct {
		Error struct {
			Code    string `json:"code"`
			Message string `json:"message"`
			Details string `json:"details"`
		} `json:"error"`
		Code    string `json:"code"`
		Message string `json:"message"`
		Details string `json:"details"`
	}
	if json.Unmarshal(body, &wrapped) == nil {
		if wrapped.Error.Code != "" {
			apiErr.Code = wrapped.Error.Code
			apiErr.Message = wrapped.Error.Message
			apiErr.Details = wrapped.Error.Details
		} else if wrapped.Code != "" {
			apiErr.Code = wrapped.Code
			apiErr.Message = wrapped.Message
			apiErr.Details = wrapped.Details
		}
	}
	return apiErr
}

// GetPerpMarkets fetches all available Kalshi Perps markets (public: GET /margin/markets).
func (c *Client) GetPerpMarkets(ctx context.Context, limit int) ([]PerpMarket, error) {
	q := url.Values{}
	if limit <= 0 || limit > 500 {
		limit = 200
	}
	q.Set("limit", strconv.Itoa(limit))
	var resp PerpMarketsResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/markets", q, nil, false, &resp); err != nil {
		return nil, err
	}
	return resp.Markets, nil
}

// GetPerpMarket fetches a single Perps market by ticker (public: GET /margin/markets/{ticker}).
func (c *Client) GetPerpMarket(ctx context.Context, ticker string) (*PerpMarket, error) {
	ticker = strings.ToUpper(strings.TrimSpace(ticker))
	var resp SinglePerpMarketResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/markets/"+url.PathEscape(ticker), nil, nil, false, &resp); err != nil {
		return nil, err
	}
	return &resp.Market, nil
}

// GetPerpOrderbook fetches and normalizes the two-sided orderbook (public: GET /margin/markets/{ticker}/orderbook).
func (c *Client) GetPerpOrderbook(ctx context.Context, ticker string, depth int) (*Orderbook, error) {
	ticker = strings.ToUpper(strings.TrimSpace(ticker))
	q := url.Values{}
	if depth > 0 {
		q.Set("depth", strconv.Itoa(depth))
	}
	var raw PerpOrderbookRawResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/markets/"+url.PathEscape(ticker)+"/orderbook", q, nil, false, &raw); err != nil {
		return nil, err
	}
	return NormalizePerpOrderbook(ticker, &raw, time.Now().UTC()), nil
}

// NormalizePerpOrderbook sorts bids descending (best bid first) and asks ascending (best ask first).
func NormalizePerpOrderbook(ticker string, raw *PerpOrderbookRawResponse, fetchedAt time.Time) *Orderbook {
	ob := &Orderbook{
		Ticker:    ticker,
		FetchedAt: fetchedAt,
	}
	for _, lvl := range raw.Orderbook.Bids {
		if len(lvl) < 2 {
			continue
		}
		p := ParseFloat(lvl[0])
		q := ParseFloat(lvl[1])
		if p > 0 && q > 0 {
			ob.Bids = append(ob.Bids, BookLevel{Price: p, Qty: q})
		}
	}
	for _, lvl := range raw.Orderbook.Asks {
		if len(lvl) < 2 {
			continue
		}
		p := ParseFloat(lvl[0])
		q := ParseFloat(lvl[1])
		if p > 0 && q > 0 {
			ob.Asks = append(ob.Asks, BookLevel{Price: p, Qty: q})
		}
	}

	sort.Slice(ob.Bids, func(i, j int) bool { return ob.Bids[i].Price > ob.Bids[j].Price })
	sort.Slice(ob.Asks, func(i, j int) bool { return ob.Asks[i].Price < ob.Asks[j].Price })

	if len(ob.Bids) > 0 {
		ob.BestBid = ob.Bids[0].Price
	}
	if len(ob.Asks) > 0 {
		ob.BestAsk = ob.Asks[0].Price
	}
	if ob.BestBid > 0 && ob.BestAsk > 0 {
		ob.MidPrice = math.Round(((ob.BestBid+ob.BestAsk)/2.0)*1000000) / 1000000
		ob.Spread = math.Round((ob.BestAsk-ob.BestBid)*1000000) / 1000000
		if ob.MidPrice > 0 {
			ob.SpreadBps = math.Round((ob.Spread/ob.MidPrice)*1000000) / 100.0
		}
	} else if ob.BestBid > 0 {
		ob.MidPrice = ob.BestBid
	} else if ob.BestAsk > 0 {
		ob.MidPrice = ob.BestAsk
	}
	return ob
}

// GetPerpTrades fetches recent public trades for a Perps ticker (public: GET /margin/trades).
func (c *Client) GetPerpTrades(ctx context.Context, ticker string, limit int) ([]PerpTrade, error) {
	q := url.Values{}
	if ticker != "" {
		q.Set("ticker", strings.ToUpper(strings.TrimSpace(ticker)))
	}
	if limit <= 0 || limit > 1000 {
		limit = 40
	}
	q.Set("limit", strconv.Itoa(limit))
	var resp PerpTradesResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/trades", q, nil, false, &resp); err != nil {
		return nil, err
	}
	return resp.Trades, nil
}

// GetMarginBalance fetches the user's Perps balance & subaccount breakdown (authenticated: GET /margin/balance).
func (c *Client) GetMarginBalance(ctx context.Context, computeAvailable bool) (*MarginBalanceResponse, error) {
	q := url.Values{}
	if computeAvailable {
		q.Set("compute_available_balance", "true")
	}
	var resp MarginBalanceResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/balance", q, nil, true, &resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

// GetMarginPositions fetches open Perps positions (authenticated: GET /margin/positions).
func (c *Client) GetMarginPositions(ctx context.Context, ticker string) ([]MarginPosition, error) {
	q := url.Values{}
	if ticker != "" {
		q.Set("ticker", strings.ToUpper(strings.TrimSpace(ticker)))
	}
	var resp MarginPositionsResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/positions", q, nil, true, &resp); err != nil {
		return nil, err
	}
	return resp.Positions, nil
}

// GetMarginRisk fetches account leverage & per-position liquidation prices (authenticated: GET /margin/risk).
func (c *Client) GetMarginRisk(ctx context.Context) (*MarginRiskResponse, error) {
	var resp MarginRiskResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/risk", nil, nil, true, &resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

// GetMarginFeeTiers fetches effective maker/taker fee rates per ticker (authenticated: GET /margin/fee_tiers).
func (c *Client) GetMarginFeeTiers(ctx context.Context) (*MarginFeeTiersResponse, error) {
	var resp MarginFeeTiersResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/fee_tiers", nil, nil, true, &resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

// GetMarginFills fetches recent Perps fills (authenticated: GET /margin/fills).
func (c *Client) GetMarginFills(ctx context.Context, ticker string, limit int) ([]MarginFill, error) {
	q := url.Values{}
	if limit <= 0 || limit > 1000 {
		limit = 50
	}
	q.Set("limit", strconv.Itoa(limit))
	if ticker != "" {
		q.Set("ticker", strings.ToUpper(strings.TrimSpace(ticker)))
	}
	var resp MarginFillsResponse
	if err := c.doRequest(ctx, http.MethodGet, "/margin/fills", q, nil, true, &resp); err != nil {
		return nil, err
	}
	return resp.Fills, nil
}

// CreateMarginOrder places a Perps order via POST /trade-api/v2/margin/orders.
func (c *Client) CreateMarginOrder(ctx context.Context, req *CreateMarginOrderRequest) (*CreateMarginOrderResponse, error) {
	if req.ClientOrderID == "" {
		req.ClientOrderID = NewClientOrderID()
	}
	if req.SelfTradePreventionType == "" {
		req.SelfTradePreventionType = "taker_at_cross"
	}
	var resp CreateMarginOrderResponse
	if err := c.doRequest(ctx, http.MethodPost, "/margin/orders", nil, req, true, &resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

// CancelMarginOrder cancels a resting Perps order via DELETE /trade-api/v2/margin/orders/{order_id}.
func (c *Client) CancelMarginOrder(ctx context.Context, orderID string) (*CancelMarginOrderResponse, error) {
	var resp CancelMarginOrderResponse
	if err := c.doRequest(ctx, http.MethodDelete, "/margin/orders/"+url.PathEscape(orderID), nil, nil, true, &resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

// CancelAllMarginOrders cancels all resting Perps orders via DELETE /trade-api/v2/margin/orders (Kill Switch).
func (c *Client) CancelAllMarginOrders(ctx context.Context) error {
	return c.doRequest(ctx, http.MethodDelete, "/margin/orders", nil, nil, true, nil)
}
