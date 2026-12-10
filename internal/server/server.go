package server

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"net/http"
	"sort"
	"strings"
	"time"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/engine"
	"kalshi-ai-scalper/internal/kalshi"
	"kalshi-ai-scalper/internal/ledger"
	"kalshi-ai-scalper/internal/server/ui"
	"kalshi-ai-scalper/internal/updater"
)

// Server serves the embedded Perps trading terminal UI, JSON/SSE API, and GitHub auto-updater endpoints.
type Server struct {
	cfgStore   *config.Store
	ledger     *ledger.Ledger
	engine     *engine.Engine
	updater    *updater.Updater
	shutdownFn func()
	mux        *http.ServeMux
}

// New creates a configured HTTP handler for the desktop UI and API.
func New(cfgStore *config.Store, l *ledger.Ledger, eng *engine.Engine, upd *updater.Updater, shutdownFn func()) *Server {
	s := &Server{
		cfgStore:   cfgStore,
		ledger:     l,
		engine:     eng,
		updater:    upd,
		shutdownFn: shutdownFn,
		mux:        http.NewServeMux(),
	}
	s.routes()
	return s
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	s.mux.ServeHTTP(w, r)
}

func (s *Server) routes() {
	s.mux.HandleFunc("/api/state", s.handleState)
	s.mux.HandleFunc("/api/stream", s.handleStream)
	s.mux.HandleFunc("/api/config", s.handleConfig)
	s.mux.HandleFunc("/api/markets/search", s.handleMarketsSearch)
	s.mux.HandleFunc("/api/instrument/select", s.handleSelectInstrument)
	s.mux.HandleFunc("/api/bot/start", s.handleBotStart)
	s.mux.HandleFunc("/api/bot/stop", s.handleBotStop)
	s.mux.HandleFunc("/api/bot/kill", s.handleKillSwitch)
	s.mux.HandleFunc("/api/trade/manual", s.handleManualTrade)
	s.mux.HandleFunc("/api/trade/close", s.handleManualClose)
	s.mux.HandleFunc("/api/ollama/test", s.handleTestOllama)
	s.mux.HandleFunc("/api/ai/analyze", s.handleAnalyzeNow)
	s.mux.HandleFunc("/api/kalshi/test", s.handleTestKalshi)
	s.mux.HandleFunc("/api/ledger/reset-paper", s.handleResetPaper)
	s.mux.HandleFunc("/api/ledger/export.csv", s.handleExportCSV)
	s.mux.HandleFunc("/api/update/check", s.handleUpdateCheck)
	s.mux.HandleFunc("/api/update/apply", s.handleUpdateApply)

	sub, _ := fs.Sub(ui.Files, ".")
	s.mux.Handle("/", http.FileServer(http.FS(sub)))
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func writeErr(w http.ResponseWriter, status int, err error) {
	writeJSON(w, status, map[string]string{"error": err.Error()})
}

func (s *Server) handleState(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, s.engine.Snapshot())
}

func (s *Server) handleStream(w http.ResponseWriter, r *http.Request) {
	flusher, ok := w.(http.Flusher)
	if !ok {
		http.Error(w, "streaming unsupported", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-cache")
	w.Header().Set("Connection", "keep-alive")

	ch := s.engine.Subscribe()
	defer s.engine.Unsubscribe(ch)

	if initBytes, err := json.Marshal(s.engine.Snapshot()); err == nil {
		fmt.Fprintf(w, "data: %s\n\n", initBytes)
		flusher.Flush()
	}

	keepalive := time.NewTicker(15 * time.Second)
	defer keepalive.Stop()

	for {
		select {
		case <-r.Context().Done():
			return
		case msg, ok := <-ch:
			if !ok {
				return
			}
			fmt.Fprintf(w, "data: %s\n\n", msg)
			flusher.Flush()
		case <-keepalive.C:
			fmt.Fprint(w, ": ping\n\n")
			flusher.Flush()
		}
	}
}

func (s *Server) handleConfig(w http.ResponseWriter, r *http.Request) {
	if r.Method == http.MethodGet {
		cfg := s.cfgStore.Get()
		masked := cfg
		if masked.KalshiPrivKeyPEM != "" {
			masked.KalshiPrivKeyPEM = "__CONFIGURED__"
		}
		writeJSON(w, http.StatusOK, masked)
		return
	}
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}

	current := s.cfgStore.Get()
	var incoming config.Config
	if err := json.NewDecoder(r.Body).Decode(&incoming); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	if incoming.KalshiPrivKeyPEM == "__CONFIGURED__" {
		incoming.KalshiPrivKeyPEM = current.KalshiPrivKeyPEM
	}
	// ActiveTicker changes go through /api/instrument/select; preserve current ticker so stale config forms never clobber it.
	if current.ActiveTicker != "" {
		incoming.ActiveTicker = current.ActiveTicker
	}
	if err := s.cfgStore.Save(&incoming); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	s.engine.ReloadClients()
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "mode": incoming.Mode})
}

func (s *Server) handleMarketsSearch(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()

	q := strings.ToLower(strings.TrimSpace(r.URL.Query().Get("q")))
	assetClass := strings.TrimSpace(r.URL.Query().Get("asset_class"))

	kc := s.engine.KalshiClient()
	all, err := kc.GetPerpMarkets(ctx, 250)
	if err != nil {
		writeErr(w, http.StatusBadGateway, err)
		return
	}

	filtered := make([]kalshi.PerpMarket, 0, len(all))
	for _, m := range all {
		if assetClass != "" && !strings.EqualFold(m.AssetClass, assetClass) {
			continue
		}
		if q != "" {
			hay := strings.ToLower(m.Ticker + " " + m.Title + " " + m.UnderlyingTicker + " " + m.AssetClass)
			if !strings.Contains(hay, q) {
				continue
			}
		}
		filtered = append(filtered, m)
	}

	sort.Slice(filtered, func(i, j int) bool {
		vi := kalshi.ParseFloat(filtered[i].Volume24hNotionalValueDollars)
		vj := kalshi.ParseFloat(filtered[j].Volume24hNotionalValueDollars)
		return vi > vj
	})

	if len(filtered) > 80 {
		filtered = filtered[:80]
	}
	writeJSON(w, http.StatusOK, map[string]any{"markets": filtered})
}

func (s *Server) handleSelectInstrument(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	var body struct {
		Ticker string `json:"ticker"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()
	if err := s.engine.SelectInstrument(ctx, body.Ticker); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "state": s.engine.Snapshot()})
}

func (s *Server) handleBotStart(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	if err := s.engine.Start(); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleBotStop(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	s.engine.Stop("")
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleKillSwitch(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	var body struct {
		Flatten bool `json:"flatten"`
	}
	_ = json.NewDecoder(r.Body).Decode(&body)
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()
	if err := s.engine.EmergencyKillSwitch(ctx, body.Flatten); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleManualTrade(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	var body struct {
		Action string  `json:"action"` // LONG | SHORT
		Qty    float64 `json:"qty"`
	}
	if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()
	if err := s.engine.ManualTrade(ctx, body.Action, body.Qty); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleManualClose(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	var body struct {
		Ticker string `json:"ticker"`
	}
	_ = json.NewDecoder(r.Body).Decode(&body)
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()
	if err := s.engine.ManualClosePosition(ctx, body.Ticker, "Manual close"); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleTestOllama(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 8*time.Second)
	defer cancel()
	models, err := s.engine.CheckOllama(ctx)
	if err != nil {
		writeErr(w, http.StatusBadGateway, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "models": models})
}

func (s *Server) handleAnalyzeNow(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	if err := s.engine.TriggerAIAnalysisNow(); err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true})
}

func (s *Server) handleTestKalshi(w http.ResponseWriter, r *http.Request) {
	ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
	defer cancel()
	bal, err := s.engine.SyncMarginAccount(ctx)
	if err != nil {
		writeErr(w, http.StatusBadRequest, err)
		return
	}
	snap := s.engine.Snapshot()
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":                 true,
		"settled_funds":      bal.SettledFunds,
		"available_balance":  fmt.Sprintf("%.4f", snap.LiveCashUSD),
		"account_equity":     fmt.Sprintf("%.4f", snap.LiveEquityUSD),
		"maintenance_margin": fmt.Sprintf("%.4f", snap.LiveMaintMarginUSD),
	})
}

func (s *Server) handleResetPaper(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	cfg := s.cfgStore.Get()
	var body struct {
		Bankroll float64 `json:"bankroll"`
	}
	_ = json.NewDecoder(r.Body).Decode(&body)
	if body.Bankroll <= 0 {
		body.Bankroll = cfg.StartingBankrollUSD
	}
	if err := s.ledger.ResetPaper(body.Bankroll); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "bankroll": body.Bankroll})
}

func (s *Server) handleExportCSV(w http.ResponseWriter, r *http.Request) {
	mode := r.URL.Query().Get("mode")
	data, err := s.ledger.ExportClosedTradesCSV(mode)
	if err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	w.Header().Set("Content-Type", "text/csv")
	w.Header().Set("Content-Disposition", "attachment; filename=kalshi-perps-scalper-trades.csv")
	_, _ = w.Write(data)
}

func (s *Server) handleUpdateCheck(w http.ResponseWriter, r *http.Request) {
	if s.updater == nil {
		writeErr(w, http.StatusServiceUnavailable, errors.New("updater not configured"))
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 12*time.Second)
	defer cancel()
	info, err := s.updater.Check(ctx)
	if err != nil {
		writeErr(w, http.StatusBadGateway, err)
		return
	}
	writeJSON(w, http.StatusOK, info)
}

func (s *Server) handleUpdateApply(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	if s.updater == nil {
		writeErr(w, http.StatusServiceUnavailable, errors.New("updater not configured"))
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 120*time.Second)
	defer cancel()
	info, err := s.updater.Check(ctx)
	if err != nil {
		writeErr(w, http.StatusBadGateway, err)
		return
	}
	if !info.UpdateAvailable {
		writeJSON(w, http.StatusOK, map[string]any{"ok": true, "message": "Already on latest version v" + info.CurrentVersion})
		return
	}
	s.engine.Stop("Applying auto-update to v" + info.LatestVersion)
	if err := s.updater.DownloadAndApply(ctx, info); err != nil {
		writeErr(w, http.StatusInternalServerError, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"ok":      true,
		"message": "Updated to v" + info.LatestVersion + " — restarting now!",
		"version": info.LatestVersion,
	})
	if s.shutdownFn != nil {
		go func() {
			time.Sleep(600 * time.Millisecond)
			s.shutdownFn()
		}()
	}
}
