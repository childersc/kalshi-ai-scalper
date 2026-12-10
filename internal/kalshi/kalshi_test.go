package kalshi

import (
	"crypto"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"encoding/base64"
	"encoding/pem"
	"math"
	"net/http"
	"testing"
	"time"
)

func TestEd25519Signing(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	der, err := x509.MarshalPKCS8PrivateKey(priv)
	if err != nil {
		t.Fatal(err)
	}
	pemBytes := pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der})

	signer, err := NewSigner("test-ed-key", pemBytes)
	if err != nil {
		t.Fatalf("NewSigner failed: %v", err)
	}
	if signer.Algorithm != AlgoEd25519 {
		t.Fatalf("expected Ed25519, got %s", signer.Algorithm)
	}

	req, _ := http.NewRequest(http.MethodGet, "https://external-api.kalshi.com/trade-api/v2/margin/balance?compute_available_balance=true", nil)
	if err := signer.SignRequest(req); err != nil {
		t.Fatalf("SignRequest failed: %v", err)
	}
	ts := req.Header.Get("KALSHI-ACCESS-TIMESTAMP")
	sigB64 := req.Header.Get("KALSHI-ACCESS-SIGNATURE")
	sig, err := base64.StdEncoding.DecodeString(sigB64)
	if err != nil {
		t.Fatalf("base64 decode: %v", err)
	}

	// Must sign path WITHOUT query string
	expectedPayload := ts + "GET/trade-api/v2/margin/balance"
	if !ed25519.Verify(pub, []byte(expectedPayload), sig) {
		t.Fatal("Ed25519 signature verification failed")
	}
}

func TestRSAPSSSigning(t *testing.T) {
	priv, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	der := x509.MarshalPKCS1PrivateKey(priv)
	pemBytes := pem.EncodeToMemory(&pem.Block{Type: "RSA PRIVATE KEY", Bytes: der})

	signer, err := NewSigner("test-rsa-key", pemBytes)
	if err != nil {
		t.Fatalf("NewSigner RSA failed: %v", err)
	}
	if signer.Algorithm != AlgoRSAPSS {
		t.Fatalf("expected RSA-PSS, got %s", signer.Algorithm)
	}

	sigB64, err := signer.SignMessage("1700000000000", "POST", "/trade-api/v2/margin/orders?subaccount=0")
	if err != nil {
		t.Fatalf("SignMessage failed: %v", err)
	}
	sig, _ := base64.StdEncoding.DecodeString(sigB64)
	hash := sha256.Sum256([]byte("1700000000000POST/trade-api/v2/margin/orders"))
	if err := rsa.VerifyPSS(&priv.PublicKey, crypto.SHA256, hash[:], sig, &rsa.PSSOptions{
		SaltLength: rsa.PSSSaltLengthEqualsHash,
		Hash:       crypto.SHA256,
	}); err != nil {
		t.Fatalf("RSA-PSS verification failed: %v", err)
	}
}

func TestNormalizePerpOrderbookAndFees(t *testing.T) {
	raw := &PerpOrderbookRawResponse{}
	raw.Orderbook.Bids = [][]string{
		{"4.7540", "100.00"},
		{"4.7551", "250.00"},
	}
	raw.Orderbook.Asks = [][]string{
		{"4.7565", "80.00"},
		{"4.7555", "120.00"},
	}

	ob := NormalizePerpOrderbook("KXBTCPERP", raw, time.Now())
	if ob.BestBid != 4.7551 {
		t.Fatalf("expected BestBid 4.7551, got %.4f", ob.BestBid)
	}
	if ob.BestAsk != 4.7555 {
		t.Fatalf("expected BestAsk 4.7555, got %.4f", ob.BestAsk)
	}
	if math.Abs(ob.Spread-0.0004) > 1e-6 {
		t.Fatalf("expected Spread 0.0004, got %.6f", ob.Spread)
	}

	// Notional $10.00 @ 12 bps taker = $0.012
	fee := EstimatePerpFeeUSD(2.0, 5.0, 12.0)
	if math.Abs(fee-0.012) > 1e-6 {
		t.Fatalf("expected $0.012 fee, got $%.6f", fee)
	}

	if snapped := SnapTick(4.75544, "0.0001"); snapped != 4.7554 {
		t.Fatalf("expected 4.7554, got %.6f", snapped)
	}
	if q := SnapQuantity(2.75, "1.00", false); q != 2.0 {
		t.Fatalf("expected integer qty 2.0, got %.2f", q)
	}
	if q := SnapQuantity(0.567, "0.01", true); q != 0.56 {
		t.Fatalf("expected fractional qty 0.56, got %.2f", q)
	}
}
