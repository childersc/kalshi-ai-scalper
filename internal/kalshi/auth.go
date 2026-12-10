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
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"time"
)

// KeyAlgorithm identifies the private key type used to sign Kalshi requests.
type KeyAlgorithm string

const (
	AlgoEd25519 KeyAlgorithm = "Ed25519"
	AlgoRSAPSS  KeyAlgorithm = "RSA-PSS-SHA256"
)

// Signer signs Kalshi Trade API v2 requests using Ed25519 or RSA-PSS (SHA-256).
type Signer struct {
	KeyID     string
	Algorithm KeyAlgorithm
	edKey     ed25519.PrivateKey
	rsaKey    *rsa.PrivateKey
}

// NewSigner parses a PEM-encoded Ed25519 or RSA private key (PKCS#8 or PKCS#1).
func NewSigner(keyID string, pemBytes []byte) (*Signer, error) {
	keyID = strings.TrimSpace(keyID)
	if keyID == "" {
		return nil, errors.New("kalshi api key id is empty")
	}
	block, _ := pem.Decode(pemBytes)
	if block == nil {
		return nil, errors.New("failed to decode PEM private key (check BEGIN/END PRIVATE KEY headers)")
	}

	// Try PKCS#8 first (supports both Ed25519 and RSA).
	if parsed, err := x509.ParsePKCS8PrivateKey(block.Bytes); err == nil {
		switch k := parsed.(type) {
		case ed25519.PrivateKey:
			return &Signer{KeyID: keyID, Algorithm: AlgoEd25519, edKey: k}, nil
		case *rsa.PrivateKey:
			return &Signer{KeyID: keyID, Algorithm: AlgoRSAPSS, rsaKey: k}, nil
		default:
			return nil, fmt.Errorf("unsupported PKCS#8 key type %T (expected Ed25519 or RSA)", parsed)
		}
	}

	// Fallback to PKCS#1 RSA private key.
	if rsaKey, err := x509.ParsePKCS1PrivateKey(block.Bytes); err == nil {
		return &Signer{KeyID: keyID, Algorithm: AlgoRSAPSS, rsaKey: rsaKey}, nil
	}

	return nil, errors.New("unable to parse private key as PKCS#8 (Ed25519/RSA) or PKCS#1 (RSA)")
}

// SignMessage signs timestampMs + UPPER(method) + pathWithoutQuery and returns base64 signature.
func (s *Signer) SignMessage(timestampMs, method, pathWithoutQuery string) (string, error) {
	if idx := strings.IndexByte(pathWithoutQuery, '?'); idx >= 0 {
		pathWithoutQuery = pathWithoutQuery[:idx]
	}
	payload := timestampMs + strings.ToUpper(method) + pathWithoutQuery

	switch s.Algorithm {
	case AlgoEd25519:
		sig := ed25519.Sign(s.edKey, []byte(payload))
		return base64.StdEncoding.EncodeToString(sig), nil
	case AlgoRSAPSS:
		hash := sha256.Sum256([]byte(payload))
		sig, err := rsa.SignPSS(rand.Reader, s.rsaKey, crypto.SHA256, hash[:], &rsa.PSSOptions{
			SaltLength: rsa.PSSSaltLengthEqualsHash,
			Hash:       crypto.SHA256,
		})
		if err != nil {
			return "", fmt.Errorf("rsa-pss sign failed: %w", err)
		}
		return base64.StdEncoding.EncodeToString(sig), nil
	default:
		return "", fmt.Errorf("unknown signer algorithm %q", s.Algorithm)
	}
}

// SignRequest attaches KALSHI-ACCESS-KEY, KALSHI-ACCESS-TIMESTAMP, and KALSHI-ACCESS-SIGNATURE headers.
func (s *Signer) SignRequest(req *http.Request) error {
	ts := strconv.FormatInt(time.Now().UnixMilli(), 10)
	sig, err := s.SignMessage(ts, req.Method, req.URL.Path)
	if err != nil {
		return err
	}
	req.Header.Set("KALSHI-ACCESS-KEY", s.KeyID)
	req.Header.Set("KALSHI-ACCESS-TIMESTAMP", ts)
	req.Header.Set("KALSHI-ACCESS-SIGNATURE", sig)
	return nil
}
