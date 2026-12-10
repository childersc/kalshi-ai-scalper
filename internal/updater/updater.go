package updater

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"
)

// DefaultRepo is the GitHub repository hosting Kalshi AI Scalper releases.
const DefaultRepo = "childersc/kalshi-ai-scalper"

// ReleaseInfo summarizes the latest GitHub Release vs the currently running version.
type ReleaseInfo struct {
	CurrentVersion  string    `json:"current_version"`
	LatestVersion   string    `json:"latest_version"`
	UpdateAvailable bool      `json:"update_available"`
	ReleaseName     string    `json:"release_name"`
	ReleaseNotes    string    `json:"release_notes"`
	ReleaseURL      string    `json:"release_url"`
	DownloadURL     string    `json:"download_url"`
	AssetName       string    `json:"asset_name"`
	AssetSize       int64     `json:"asset_size"`
	CheckedAt       time.Time `json:"checked_at"`
}

// Updater checks GitHub Releases and performs atomic self-updates on Windows/Linux.
type Updater struct {
	Repo           string
	CurrentVersion string
	HTTPClient     *http.Client
	APIBaseURL     string
}

// New creates an Updater for the given repo and current version.
func New(repo, currentVersion string) *Updater {
	if strings.TrimSpace(repo) == "" {
		repo = DefaultRepo
	}
	return &Updater{
		Repo:           repo,
		CurrentVersion: normalizeVersion(currentVersion),
		APIBaseURL:     "https://api.github.com",
		HTTPClient:     &http.Client{Timeout: 30 * time.Second},
	}
}

// CleanupOldBinary removes leftover .old executable left behind after a Windows self-update.
func CleanupOldBinary() {
	exe, err := os.Executable()
	if err != nil {
		return
	}
	_ = os.Remove(exe + ".old")
}

// Check queries GitHub Releases for the latest release and compares versions.
func (u *Updater) Check(ctx context.Context) (*ReleaseInfo, error) {
	endpoint := fmt.Sprintf("%s/repos/%s/releases/latest", strings.TrimRight(u.APIBaseURL, "/"), u.Repo)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Accept", "application/vnd.github+json")
	req.Header.Set("User-Agent", "KalshiPerpsAIScalper-Updater/"+u.CurrentVersion)

	resp, err := u.HTTPClient.Do(req)
	if err != nil {
		return nil, fmt.Errorf("github release check failed: %w", err)
	}
	defer resp.Body.Close()

	body, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode == http.StatusNotFound {
		return &ReleaseInfo{
			CurrentVersion:  u.CurrentVersion,
			LatestVersion:   u.CurrentVersion,
			UpdateAvailable: false,
			ReleaseNotes:    "No GitHub releases published yet.",
			CheckedAt:       time.Now().UTC(),
		}, nil
	}
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("github api HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(body)))
	}

	var gh struct {
		TagName string `json:"tag_name"`
		Name    string `json:"name"`
		Body    string `json:"body"`
		HTMLURL string `json:"html_url"`
		Assets  []struct {
			Name               string `json:"name"`
			Size               int64  `json:"size"`
			BrowserDownloadURL string `json:"browser_download_url"`
		} `json:"assets"`
	}
	if err := json.Unmarshal(body, &gh); err != nil {
		return nil, err
	}

	latest := normalizeVersion(gh.TagName)
	info := &ReleaseInfo{
		CurrentVersion:  u.CurrentVersion,
		LatestVersion:   latest,
		UpdateAvailable: CompareVersions(latest, u.CurrentVersion) > 0,
		ReleaseName:     gh.Name,
		ReleaseNotes:    gh.Body,
		ReleaseURL:      gh.HTMLURL,
		CheckedAt:       time.Now().UTC(),
	}

	wantExt := ".exe"
	if runtime.GOOS != "windows" {
		wantExt = "linux"
	}
	for _, a := range gh.Assets {
		lower := strings.ToLower(a.Name)
		if runtime.GOOS == "windows" && strings.HasSuffix(lower, ".exe") {
			info.DownloadURL = a.BrowserDownloadURL
			info.AssetName = a.Name
			info.AssetSize = a.Size
			break
		}
		if runtime.GOOS != "windows" && strings.Contains(lower, wantExt) && !strings.HasSuffix(lower, ".zip") {
			info.DownloadURL = a.BrowserDownloadURL
			info.AssetName = a.Name
			info.AssetSize = a.Size
			break
		}
	}
	return info, nil
}

// DownloadAndApply downloads the latest executable asset, swaps the running binary, and spawns the new version.
// The caller should initiate graceful shutdown immediately after a nil error return.
func (u *Updater) DownloadAndApply(ctx context.Context, info *ReleaseInfo) error {
	if info == nil || info.DownloadURL == "" {
		return errors.New("no downloadable binary asset found in the latest GitHub release")
	}

	exePath, err := os.Executable()
	if err != nil {
		return fmt.Errorf("resolve executable path: %w", err)
	}
	exePath, _ = filepath.EvalSymlinks(exePath)

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, info.DownloadURL, nil)
	if err != nil {
		return err
	}
	req.Header.Set("User-Agent", "KalshiPerpsAIScalper-Updater/"+u.CurrentVersion)

	dlClient := &http.Client{Timeout: 120 * time.Second}
	resp, err := dlClient.Do(req)
	if err != nil {
		return fmt.Errorf("download update failed: %w", err)
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("download update HTTP %d", resp.StatusCode)
	}

	newPath := exePath + ".new"
	f, err := os.OpenFile(newPath, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, 0o755)
	if err != nil {
		return fmt.Errorf("create staged update file: %w", err)
	}
	written, copyErr := io.Copy(f, resp.Body)
	closeErr := f.Close()
	if copyErr != nil {
		_ = os.Remove(newPath)
		return fmt.Errorf("write update binary: %w", copyErr)
	}
	if closeErr != nil {
		_ = os.Remove(newPath)
		return closeErr
	}
	if written < 1024*500 {
		_ = os.Remove(newPath)
		return fmt.Errorf("downloaded file too small (%d bytes), aborting update", written)
	}

	// Sanity check PE header ("MZ") on Windows
	if runtime.GOOS == "windows" {
		hdr := make([]byte, 2)
		if rf, err := os.Open(newPath); err == nil {
			_, _ = rf.Read(hdr)
			rf.Close()
		}
		if hdr[0] != 'M' || hdr[1] != 'Z' {
			_ = os.Remove(newPath)
			return errors.New("downloaded update is not a valid Windows executable (missing MZ header)")
		}
	}

	// Atomic rename swap (Windows allows renaming a running .exe to .old!)
	oldPath := exePath + ".old"
	_ = os.Remove(oldPath)
	if err := os.Rename(exePath, oldPath); err != nil {
		_ = os.Remove(newPath)
		return fmt.Errorf("backup running executable: %w", err)
	}
	if err := os.Rename(newPath, exePath); err != nil {
		// Roll back
		_ = os.Rename(oldPath, exePath)
		return fmt.Errorf("install new executable: %w", err)
	}

	// Launch the newly installed executable with the same arguments (delay slightly via child startup)
	cmd := exec.Command(exePath, os.Args[1:]...)
	cmd.Stdout = os.Stdout
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("updated binary installed, but failed to relaunch automatically (%v) — please double-click KalshiAIScalper.exe", err)
	}
	return nil
}

func normalizeVersion(v string) string {
	v = strings.TrimSpace(v)
	v = strings.TrimPrefix(v, "v")
	if idx := strings.IndexByte(v, '-'); idx >= 0 {
		v = v[:idx]
	}
	if v == "" {
		return "0.0.0"
	}
	return v
}

// CompareVersions returns +1 if a > b, -1 if a < b, 0 if equal (semver major.minor.patch).
func CompareVersions(a, b string) int {
	pa := parseSemver(normalizeVersion(a))
	pb := parseSemver(normalizeVersion(b))
	for i := 0; i < 3; i++ {
		if pa[i] > pb[i] {
			return 1
		}
		if pa[i] < pb[i] {
			return -1
		}
	}
	return 0
}

func parseSemver(v string) [3]int {
	var out [3]int
	parts := strings.Split(v, ".")
	for i := 0; i < len(parts) && i < 3; i++ {
		n, _ := strconv.Atoi(parts[i])
		out[i] = n
	}
	return out
}
