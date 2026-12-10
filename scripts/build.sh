#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
mkdir -p "$DIST_DIR"

echo "==> Running Go test suite..."
(cd "$ROOT_DIR" && go test -v -race ./...)

echo "==> Building Windows x64 standalone executable (KalshiAIScalper.exe)..."
(cd "$ROOT_DIR" && CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o "$DIST_DIR/KalshiAIScalper.exe" .)

echo "==> Building Linux x64 binary for local verification..."
(cd "$ROOT_DIR" && CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -trimpath -ldflags="-s -w" -o "$DIST_DIR/kalshi-ai-scalper-linux" .)

echo "==> Packaging Windows release ZIP..."
STAGE="$DIST_DIR/KalshiAIScalper-Windows-x64"
rm -rf "$STAGE" "$DIST_DIR/KalshiAIScalper-Windows-x64.zip"
mkdir -p "$STAGE"
cp "$DIST_DIR/KalshiAIScalper.exe" "$STAGE/"
cp "$ROOT_DIR/README.md" "$STAGE/"
cp "$ROOT_DIR/config.example.json" "$STAGE/"

if command -v zip >/dev/null 2>&1; then
  (cd "$DIST_DIR" && zip -rq "KalshiAIScalper-Windows-x64.zip" "KalshiAIScalper-Windows-x64")
else
  python3 -c "import shutil; shutil.make_archive('$DIST_DIR/KalshiAIScalper-Windows-x64', 'zip', '$DIST_DIR', 'KalshiAIScalper-Windows-x64')"
fi

echo "==> Build artifacts:"
ls -lh "$DIST_DIR/KalshiAIScalper.exe" "$DIST_DIR/KalshiAIScalper-Windows-x64.zip"
file "$DIST_DIR/KalshiAIScalper.exe"
