package kalshi

import (
	"fmt"
	"math"
	"strconv"
	"strings"
)

// EstimatePerpFeeUSD computes Kalshi Perps fee in USD:
// notional (contracts * price) * (feeBps / 10000).
func EstimatePerpFeeUSD(contracts, priceDollars, feeBps float64) float64 {
	if contracts <= 0 || priceDollars <= 0 || feeBps <= 0 {
		return 0
	}
	notional := contracts * priceDollars
	fee := notional * (feeBps / 10000.0)
	return math.Round(fee*1000000) / 1000000
}

// SnapTick snaps a dollar price to the market's tick_size (e.g. "0.0001").
func SnapTick(price float64, tickSizeStr string) float64 {
	if price <= 0 {
		return 0
	}
	tick := ParseFloat(tickSizeStr)
	if tick <= 0 {
		tick = 0.0001
	}
	snapped := math.Round(price/tick) * tick
	if snapped < tick {
		snapped = tick
	}
	return math.Round(snapped*1000000) / 1000000
}

// FormatPriceForTick formats a price with the decimal precision matching tickSizeStr (at least 4 decimals).
func FormatPriceForTick(price float64, tickSizeStr string) string {
	dec := 4
	if idx := strings.IndexByte(tickSizeStr, '.'); idx >= 0 {
		trimmed := strings.TrimRight(tickSizeStr[idx+1:], "0")
		if len(trimmed) > dec {
			dec = len(trimmed)
		}
	}
	if dec > 6 {
		dec = 6
	}
	return fmt.Sprintf("%.*f", dec, price)
}

// SnapQuantity snaps a desired quantity down to valid Perps order quantity steps,
// honoring fractional_trading_enabled and minimum_quantity.
func SnapQuantity(qty float64, minQtyStr string, fractional bool) float64 {
	minQty := ParseFloat(minQtyStr)
	if minQty <= 0 {
		if fractional {
			minQty = 0.01
		} else {
			minQty = 1.0
		}
	}
	if qty < minQty {
		return 0
	}
	if !fractional {
		step := math.Max(1.0, math.Round(minQty))
		snapped := math.Floor(qty/step) * step
		if snapped < minQty {
			return 0
		}
		return snapped
	}
	// Fractional enabled (e.g. equities perps with minQty 0.01)
	snapped := math.Floor(qty/minQty) * minQty
	snapped = math.Round(snapped*10000) / 10000
	if snapped < minQty {
		return 0
	}
	return snapped
}

// FormatCount formats a Perps contract quantity as a 2-decimal fixed-point string (e.g. "2.00" or "0.45").
func FormatCount(qty float64) string {
	return fmt.Sprintf("%.2f", qty)
}

// ParseFloat parses a fixed-point string into float64, returning 0 on empty/error.
func ParseFloat(s string) float64 {
	if s == "" {
		return 0
	}
	v, err := strconv.ParseFloat(s, 64)
	if err != nil {
		return 0
	}
	return v
}
