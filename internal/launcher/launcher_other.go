//go:build !windows

package launcher

import "os/exec"

// OpenDesktopApp opens the URL on non-Windows systems if xdg-open is available.
func OpenDesktopApp(url string) {
	_ = exec.Command("xdg-open", url).Start()
}
