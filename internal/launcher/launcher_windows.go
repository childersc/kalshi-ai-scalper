//go:build windows

package launcher

import (
	"os"
	"os/exec"
	"path/filepath"
)

// OpenDesktopApp opens the local UI in an app-style Edge/Chrome window on Windows,
// falling back to the default system browser if neither is found.
func OpenDesktopApp(url string) {
	candidates := []string{
		filepath.Join(os.Getenv("ProgramFiles(x86)"), "Microsoft", "Edge", "Application", "msedge.exe"),
		filepath.Join(os.Getenv("ProgramFiles"), "Microsoft", "Edge", "Application", "msedge.exe"),
		filepath.Join(os.Getenv("ProgramFiles"), "Google", "Chrome", "Application", "chrome.exe"),
		filepath.Join(os.Getenv("ProgramFiles(x86)"), "Google", "Chrome", "Application", "chrome.exe"),
		filepath.Join(os.Getenv("LocalAppData"), "Google", "Chrome", "Application", "chrome.exe"),
	}

	for _, bin := range candidates {
		if bin == "" {
			continue
		}
		if _, err := os.Stat(bin); err == nil {
			cmd := exec.Command(bin, "--app="+url, "--window-size=1480,940")
			if err := cmd.Start(); err == nil {
				return
			}
		}
	}

	// Fallback to Windows default browser
	_ = exec.Command("rundll32", "url.dll,FileProtocolHandler", url).Start()
}
