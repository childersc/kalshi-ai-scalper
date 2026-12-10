package kalshi

import "time"

// TimestampedPrice matches Perps reference_price / liquidation_mark_price / settlement_mark_price.
type TimestampedPrice struct {
	Price string `json:"price"`
	TSMs  int64  `json:"ts_ms"`
}

// MarketSchedule represents trading session open/close schedule for non-24/7 Perps (e.g. Equities).
type MarketSchedule struct {
	IsOpen      bool   `json:"is_open"`
	NextCloseTS *int64 `json:"next_close_ts"`
	NextOpenTS  *int64 `json:"next_open_ts"`
}

// PerpMarket matches GET /trade-api/v2/margin/markets and GET /trade-api/v2/margin/markets/{ticker}.
type PerpMarket struct {
	Ticker                           string             `json:"ticker"`
	MarketID                         string             `json:"market_id"`
	MarketVersion                    int                `json:"market_version"`
	Title                            string             `json:"title"`
	AssetClass                       string             `json:"asset_class"` // Crypto, Equities, Indices, Metals, FX, Energy
	UnderlyingTicker                 string             `json:"underlying_ticker"`
	UnderlyingMultiplier             string             `json:"underlying_multiplier"`
	ContractSize                     string             `json:"contract_size"`
	Status                           string             `json:"status"`
	Bid                              string             `json:"bid"`
	Ask                              string             `json:"ask"`
	BidSizeFP                        string             `json:"bid_size_fp"`
	AskSizeFP                        string             `json:"ask_size_fp"`
	Price                            string             `json:"price"` // Last trade price
	TickSize                         string             `json:"tick_size"`
	MinimumQuantity                  string             `json:"minimum_quantity"`
	FractionalTradingEnabled         bool               `json:"fractional_trading_enabled"`
	LeverageEstimate                 float64            `json:"leverage_estimate"`
	OpenInterest                     string             `json:"open_interest"`
	OpenInterestNotionalValueDollars string             `json:"open_interest_notional_value_dollars"`
	Volume                           string             `json:"volume"`
	Volume24h                        string             `json:"volume_24h"`
	Volume24hNotionalValueDollars    string             `json:"volume_24h_notional_value_dollars"`
	TakerLongVolume24h               string             `json:"taker_long_volume_24h"`
	TakerShortVolume24h              string             `json:"taker_short_volume_24h"`
	FundingCap                       float64            `json:"funding_cap"`
	FundingDeadband                  float64            `json:"funding_deadband"`
	ReferencePrice                   *TimestampedPrice  `json:"reference_price"`
	LiquidationMarkPrice             *TimestampedPrice  `json:"liquidation_mark_price"`
	SettlementMarkPrice              *TimestampedPrice  `json:"settlement_mark_price"`
	Schedule                         *MarketSchedule    `json:"schedule"`
	ExchangeIndex                    int                `json:"exchange_index"`
}

// IsTradable returns true if market status is active and (if scheduled) currently open.
func (m *PerpMarket) IsTradable() bool {
	if m.Status != "active" && m.Status != "open" {
		return false
	}
	if m.Schedule != nil && !m.Schedule.IsOpen {
		return false
	}
	return true
}

// PerpMarketsResponse wraps GET /margin/markets.
type PerpMarketsResponse struct {
	Markets []PerpMarket `json:"markets"`
	Cursor  string       `json:"cursor"`
}

// SinglePerpMarketResponse wraps GET /margin/markets/{ticker}.
type SinglePerpMarketResponse struct {
	Market PerpMarket `json:"market"`
}

// BookLevel is a single normalized Perps orderbook level.
type BookLevel struct {
	Price float64 `json:"price"` // Dollars per contract
	Qty   float64 `json:"qty"`   // Contracts available
}

// Orderbook is a normalized two-sided Perps orderbook.
type Orderbook struct {
	Ticker    string      `json:"ticker"`
	Bids      []BookLevel `json:"bids"`      // Sorted descending (best/highest bid first)
	Asks      []BookLevel `json:"asks"`      // Sorted ascending (best/lowest ask first)
	BestBid   float64     `json:"best_bid"`
	BestAsk   float64     `json:"best_ask"`
	MidPrice  float64     `json:"mid_price"`
	Spread    float64     `json:"spread"`     // BestAsk - BestBid ($)
	SpreadBps float64     `json:"spread_bps"` // (Spread / MidPrice) * 10000
	FetchedAt time.Time   `json:"fetched_at"`
}

// PerpOrderbookRawResponse matches GET /margin/markets/{ticker}/orderbook.
type PerpOrderbookRawResponse struct {
	Orderbook struct {
		Bids [][]string `json:"bids"`
		Asks [][]string `json:"asks"`
	} `json:"orderbook"`
}

// PerpTrade matches GET /margin/trades items.
type PerpTrade struct {
	TradeID      string `json:"trade_id"`
	Ticker       string `json:"ticker"`
	Count        string `json:"count"`
	Price        string `json:"price"`
	TakerSide    string `json:"taker_side"` // "bid" (buyer) or "ask" (seller)
	CreatedTime  string `json:"created_time"`
	IsBlockTrade bool   `json:"is_block_trade"`
}

// PerpTradesResponse wraps GET /margin/trades.
type PerpTradesResponse struct {
	Trades []PerpTrade `json:"trades"`
	Cursor string      `json:"cursor"`
}

// SubaccountBalance matches GET /margin/balance subaccount_balances entries.
type SubaccountBalance struct {
	Subaccount          int    `json:"subaccount"`
	SubaccountType      string `json:"subaccount_type"` // "cross" | "isolated"
	PositionValue       string `json:"position_value"`
	AccountEquity       string `json:"account_equity"`
	MaintenanceMargin   string `json:"maintenance_margin"`
	InitialMargin       string `json:"initial_margin"`
	RestingOrdersMargin string `json:"resting_orders_margin"`
	AvailableBalance    string `json:"available_balance"`
}

// MarginBalanceResponse matches GET /margin/balance.
type MarginBalanceResponse struct {
	SubaccountBalances []SubaccountBalance `json:"subaccount_balances"`
	SettledFunds       string              `json:"settled_funds"`
}

// MarginPosition matches GET /margin/positions items.
type MarginPosition struct {
	Subaccount     int     `json:"subaccount"`
	SubaccountType string  `json:"subaccount_type"`
	MarketTicker   string  `json:"market_ticker"`
	Position       string  `json:"position"` // Positive = LONG, Negative = SHORT
	EntryPrice     string  `json:"entry_price"`
	UnrealizedPnL  string  `json:"unrealized_pnl"`
	Fees           string  `json:"fees"`
	IsPortfolio    bool    `json:"is_portfolio"`
	MarginUsed     string  `json:"margin_used"`
	ROE            float64 `json:"roe"`
}

// MarginPositionsResponse wraps GET /margin/positions.
type MarginPositionsResponse struct {
	Positions []MarginPosition `json:"positions"`
}

// MarginRiskPosition matches GET /margin/risk positions items.
type MarginRiskPosition struct {
	Subaccount                int     `json:"subaccount"`
	SubaccountType            string  `json:"subaccount_type"`
	MarketTicker              string  `json:"market_ticker"`
	Position                  string  `json:"position"`
	MarkPrice                 string  `json:"mark_price"`
	PositionNotional          string  `json:"position_notional"`
	MaintenanceMarginRequired string  `json:"maintenance_margin_required"`
	PositionLeverage          float64 `json:"position_leverage"`
	EstimatedLiquidationPrice string  `json:"estimated_liquidation_price"`
}

// MarginRiskResponse matches GET /margin/risk.
type MarginRiskResponse struct {
	TotalPositionNotional  string               `json:"total_position_notional"`
	TotalMaintenanceMargin string               `json:"total_maintenance_margin"`
	AccountLeverage        *float64             `json:"account_leverage"`
	Positions              []MarginRiskPosition `json:"positions"`
}

// MarginFeeTiersResponse matches GET /margin/fee_tiers.
type MarginFeeTiersResponse struct {
	MakerFeeRates map[string]float64 `json:"maker_fee_rates"`
	TakerFeeRates map[string]float64 `json:"taker_fee_rates"`
}

// MarginFill matches GET /margin/fills items.
type MarginFill struct {
	FillID      string `json:"fill_id"`
	OrderID     string `json:"order_id"`
	Ticker      string `json:"ticker"`
	Side        string `json:"side"` // bid | ask
	Count       string `json:"count"`
	Price       string `json:"price"`
	IsTaker     bool   `json:"is_taker"`
	Fee         string `json:"fee"`
	CreatedTime string `json:"created_time"`
}

// MarginFillsResponse wraps GET /margin/fills.
type MarginFillsResponse struct {
	Fills  []MarginFill `json:"fills"`
	Cursor string       `json:"cursor"`
}

// CreateMarginOrderRequest matches POST /trade-api/v2/margin/orders.
type CreateMarginOrderRequest struct {
	ClientOrderID           string `json:"client_order_id"`
	Ticker                  string `json:"ticker"`
	Side                    string `json:"side"`  // "bid" (buy/long) or "ask" (sell/short)
	Count                   string `json:"count"` // Fixed-point string e.g. "2.00" or "0.50"
	Price                   string `json:"price"` // Fixed-point dollars per contract e.g. "4.7554"
	TimeInForce             string `json:"time_in_force"`
	SelfTradePreventionType string `json:"self_trade_prevention_type"`
	PostOnly                bool   `json:"post_only"`
	CancelOrderOnPause      bool   `json:"cancel_order_on_pause"`
	ReduceOnly              bool   `json:"reduce_only"`
	ExpirationTime          int64  `json:"expiration_time,omitempty"`
	Subaccount              *int   `json:"subaccount,omitempty"`
	MarketVersion           int    `json:"market_version,omitempty"`
}

// CreateMarginOrderResponse matches POST /trade-api/v2/margin/orders response.
type CreateMarginOrderResponse struct {
	OrderID          string `json:"order_id"`
	ClientOrderID    string `json:"client_order_id"`
	FillCount        string `json:"fill_count"`
	RemainingCount   string `json:"remaining_count"`
	AverageFillPrice string `json:"average_fill_price"`
	AverageFeePaid   string `json:"average_fee_paid"`
}

// CancelMarginOrderResponse matches DELETE /trade-api/v2/margin/orders/{order_id}.
type CancelMarginOrderResponse struct {
	OrderID       string `json:"order_id"`
	ClientOrderID string `json:"client_order_id"`
	ReducedBy     string `json:"reduced_by"`
}

// APIError captures Kalshi structured error responses.
type APIError struct {
	StatusCode int
	Code       string `json:"code"`
	Message    string `json:"message"`
	Details    string `json:"details"`
	RawBody    string
}

func (e *APIError) Error() string {
	if e.Code != "" {
		if e.Details != "" {
			return "kalshi perps api " + e.Code + ": " + e.Message + " (" + e.Details + ")"
		}
		return "kalshi perps api " + e.Code + ": " + e.Message
	}
	return "kalshi perps api error: " + e.RawBody
}
