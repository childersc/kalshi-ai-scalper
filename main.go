package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"

	"kalshi-ai-scalper/internal/config"
	"kalshi-ai-scalper/internal/engine"
	"kalshi-ai-scalper/internal/launcher"
	"kalshi-ai-scalper/internal/ledger"
	"kalshi-ai-scalper/internal/server"
	"kalshi-ai-scalper/internal/updater"
)

const version = "2.2.1"

func main() {
	updater.CleanupOldBinary()

	var (
		addr     = flag.String("addr", "", "HTTP listen address (default from config, e.g. 127.0.0.1:8787)")
		dataDir  = flag.String("data", "", "Directory for persistent config and Win/Loss trade ledger")
		noOpenUI = flag.Bool("no-browser", false, "Do not auto-open desktop UI window on startup")
	)
	flag.Parse()

	resolvedDataDir := *dataDir
	if resolvedDataDir == "" {
		exePath, err := os.Executable()
		if err == nil {
			resolvedDataDir = filepath.Join(filepath.Dir(exePath), "data")
		} else {
			resolvedDataDir = "data"
		}
	}

	cfgStore, err := config.NewStore(resolvedDataDir)
	if err != nil {
		log.Fatalf("Failed to initialize config store: %v", err)
	}
	cfg := cfgStore.Get()

	listenAddr := cfg.ListenAddr
	if *addr != "" {
		listenAddr = *addr
	}

	tradeLedger, err := ledger.NewLedger(resolvedDataDir, cfg.StartingBankrollUSD)
	if err != nil {
		log.Fatalf("Failed to initialize trade ledger: %v", err)
	}

	eng := engine.New(cfgStore, tradeLedger)
	upd := updater.New(updater.DefaultRepo, version)

	quitCh := make(chan struct{}, 1)
	triggerShutdown := func() {
		select {
		case quitCh <- struct{}{}:
		default:
		}
	}

	srv := server.New(cfgStore, tradeLedger, eng, upd, triggerShutdown)

	ln, err := net.Listen("tcp", listenAddr)
	if err != nil {
		ln, err = net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			log.Fatalf("Failed to bind local HTTP server: %v", err)
		}
	}

	url := "http://" + ln.Addr().String()
	httpServer := &http.Server{
		Handler:           srv,
		ReadHeaderTimeout: 10 * time.Second,
	}

	fmt.Println("===============================================================")
	fmt.Printf("  Kalshi Perps AI Scalper v%s (Local Ollama + /margin/*)\n", version)
	fmt.Printf("  GitHub Repo : https://github.com/%s\n", updater.DefaultRepo)
	fmt.Printf("  Terminal UI : %s\n", url)
	fmt.Printf("  Data Folder : %s\n", resolvedDataDir)
	fmt.Printf("  Active Perp : %s | Mode: %s (Bankroll: $%.2f)\n", cfg.ActiveTicker, cfg.Mode, cfg.StartingBankrollUSD)
	fmt.Println("  Press Ctrl+C to shut down cleanly.")
	fmt.Println("===============================================================")

	// Start the always-on live Kalshi Perps market data feed immediately!
	eng.StartMarketFeed()

	if !*noOpenUI && cfg.AutoOpenUI {
		go func() {
			time.Sleep(450 * time.Millisecond)
			launcher.OpenDesktopApp(url)
		}()
	}

	go func() {
		if err := httpServer.Serve(ln); err != nil && err != http.ErrServerClosed {
			log.Fatalf("HTTP server error: %v", err)
		}
	}()

	sigCh := make(chan os.Signal, 1)
	signal.Notify(sigCh, os.Interrupt, syscall.SIGTERM)

	select {
	case <-sigCh:
	case <-quitCh:
	}

	fmt.Println("\nShutting down Kalshi Perps AI Scalper...")
	eng.Shutdown()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	_ = httpServer.Shutdown(ctx)
}
