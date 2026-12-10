use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

pub const GITHUB_REPO: &str = "childersc/kalshi-ai-scalper";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub asset_url: String,
    pub asset_name: String,
    pub notes: String,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.display()));
        let _ = fs::remove_file(old);
    }
}

pub fn compare_versions(a: &str, b: &str) -> i32 {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches('v')
            .split('-')
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let va = parse(a);
    let vb = parse(b);
    let n = va.len().max(vb.len());
    for i in 0..n {
        let xa = *va.get(i).unwrap_or(&0);
        let xb = *vb.get(i).unwrap_or(&0);
        if xa < xb {
            return -1;
        }
        if xa > xb {
            return 1;
        }
    }
    0
}

pub async fn check_latest(current_version: &str) -> Result<UpdateInfo> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", GITHUB_REPO);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(format!("KalshiAIScalper/{}", current_version))
        .build()?;
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("GitHub releases HTTP {}", resp.status().as_u16()));
    }
    let rel: GhRelease = resp.json().await?;
    let latest = rel.tag_name.trim_start_matches('v').to_string();

    let wanted = if cfg!(windows) {
        "KalshiAIScalper.exe"
    } else {
        "kalshi-ai-scalper-linux"
    };
    let mut asset_url = String::new();
    let mut asset_name = String::new();
    for a in &rel.assets {
        if a.name.eq_ignore_ascii_case(wanted) {
            asset_url = a.browser_download_url.clone();
            asset_name = a.name.clone();
            break;
        }
    }

    Ok(UpdateInfo {
        current_version: current_version.to_string(),
        latest_version: latest.clone(),
        update_available: compare_versions(current_version, &latest) < 0 && !asset_url.is_empty(),
        release_url: rel.html_url,
        asset_url,
        asset_name,
        notes: rel.body,
    })
}

pub async fn download_and_apply(current_version: &str) -> Result<String> {
    let info = check_latest(current_version).await?;
    if !info.update_available || info.asset_url.is_empty() {
        return Ok(format!("Already up to date (v{})", current_version));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent(format!("KalshiAIScalper/{}", current_version))
        .build()?;
    let bytes = client.get(&info.asset_url).send().await?.bytes().await?;
    if bytes.len() < 100_000 {
        return Err(anyhow!("Downloaded update binary is unexpectedly small"));
    }
    if cfg!(windows) && (bytes.len() < 2 || bytes[0] != b'M' || bytes[1] != b'Z') {
        return Err(anyhow!("Downloaded file is not a valid Windows PE executable"));
    }

    let exe = std::env::current_exe()?;
    let new_path = PathBuf::from(format!("{}.new", exe.display()));
    let old_path = PathBuf::from(format!("{}.old", exe.display()));

    fs::write(&new_path, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&new_path, fs::Permissions::from_mode(0o755));
    }
    let _ = fs::remove_file(&old_path);
    fs::rename(&exe, &old_path)?;
    if let Err(e) = fs::rename(&new_path, &exe) {
        let _ = fs::rename(&old_path, &exe);
        return Err(anyhow!("Failed to replace executable: {}", e));
    }

    let _ = std::process::Command::new(&exe).spawn();
    Ok(format!("Updated to v{} — restarting...", info.latest_version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_correctly() {
        assert_eq!(compare_versions("2.2.1", "3.0.0"), -1);
        assert_eq!(compare_versions("3.0.0", "3.0.0"), 0);
        assert_eq!(compare_versions("3.1.0", "3.0.9"), 1);
    }
}
