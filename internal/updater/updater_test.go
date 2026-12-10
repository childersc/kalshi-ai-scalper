package updater

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestCompareVersionsAndCheck(t *testing.T) {
	if CompareVersions("2.2.0", "2.1.0") <= 0 {
		t.Fatal("expected 2.2.0 > 2.1.0")
	}
	if CompareVersions("v2.1.0", "2.1.0-perps") != 0 {
		t.Fatal("expected v2.1.0 == 2.1.0-perps")
	}
	if CompareVersions("2.0.9", "2.1.0") >= 0 {
		t.Fatal("expected 2.0.9 < 2.1.0")
	}

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewEncoder(w).Encode(map[string]any{
			"tag_name": "v2.2.0",
			"name":     "Kalshi Perps AI Scalper v2.2.0",
			"body":     "New features and improvements.",
			"html_url": "https://github.com/childersc/kalshi-ai-scalper/releases/tag/v2.2.0",
			"assets": []map[string]any{
				{"name": "KalshiAIScalper.exe", "size": 7500000, "browser_download_url": "https://example.com/KalshiAIScalper.exe"},
				{"name": "kalshi-ai-scalper-linux", "size": 7400000, "browser_download_url": "https://example.com/kalshi-ai-scalper-linux"},
			},
		})
	}))
	defer srv.Close()

	u := New("childersc/kalshi-ai-scalper", "2.1.0")
	u.APIBaseURL = srv.URL
	info, err := u.Check(context.Background())
	if err != nil {
		t.Fatalf("Check failed: %v", err)
	}
	if !info.UpdateAvailable || info.LatestVersion != "2.2.0" || info.DownloadURL == "" {
		t.Fatalf("unexpected release info: %+v", info)
	}
}
