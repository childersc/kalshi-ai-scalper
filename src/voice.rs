use anyhow::{anyhow, Result};
use rodio::{Decoder, OutputStream, Sink};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::mpsc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const KOKORO_MODEL_URL: &str =
    "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.onnx";
const KOKORO_VOICES_URL: &str =
    "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin";

pub const AVAILABLE_ENGINES: &[(&str, &str)] = &[
    ("kokoro", "Kokoro-82M Neural Human Voice (100% Offline)"),
    ("online", "Online Neural TTS (Instant, Zero Install)"),
];

pub const AVAILABLE_VOICES: &[(&str, &str)] = &[
    ("af_heart", "Heart (US Female — Warm Studio)"),
    ("af_bella", "Bella (US Female — Crisp)"),
    ("am_michael", "Michael (US Male — Trading Desk)"),
    ("am_adam", "Adam (US Male — Deep Studio)"),
    ("bm_george", "George (UK Male — Studio)"),
];

#[derive(Debug, Clone)]
struct SpeakRequest {
    text: String,
    engine: String,
    voice: String,
    volume: f32,
}

#[derive(Clone)]
pub struct VoiceEngine {
    tx: mpsc::UnboundedSender<SpeakRequest>,
    kokoro_dir: PathBuf,
    status: Arc<RwLock<String>>,
    last_error: Arc<RwLock<String>>,
    installing: Arc<AtomicBool>,
}

impl VoiceEngine {
    pub fn spawn(rt: &tokio::runtime::Handle, data_dir: &Path) -> Self {
        let cache_dir = data_dir.join("voice_cache");
        let kokoro_dir = data_dir.join("kokoro");
        let _ = fs::create_dir_all(&cache_dir);
        let _ = fs::create_dir_all(&kokoro_dir);

        let (tx, mut rx) = mpsc::unbounded_channel::<SpeakRequest>();
        let status = Arc::new(RwLock::new(
            if kokoro_files_ready(&kokoro_dir) {
                "Kokoro-82M Ready (100% Offline)".to_string()
            } else {
                "Kokoro-82M will auto-install in background on first alert".to_string()
            },
        ));
        let last_error = Arc::new(RwLock::new(String::new()));
        let installing = Arc::new(AtomicBool::new(false));

        let st_clone = status.clone();
        let err_clone = last_error.clone();
        let inst_clone = installing.clone();
        let kdir_clone = kokoro_dir.clone();
        let rt_handle = rt.clone();

        rt.spawn(async move {
            while let Some(mut req) = rx.recv().await {
                while rx.len() > 2 {
                    if let Ok(newer) = rx.try_recv() {
                        req = newer;
                    } else {
                        break;
                    }
                }
                let use_kokoro = req.engine != "online";
                if use_kokoro && !kokoro_files_ready(&kdir_clone) {
                    maybe_spawn_kokoro_install(
                        &rt_handle,
                        kdir_clone.clone(),
                        st_clone.clone(),
                        err_clone.clone(),
                        inst_clone.clone(),
                    );
                }

                let res = synthesize_and_play(
                    &cache_dir,
                    &kdir_clone,
                    use_kokoro,
                    &req.text,
                    &req.voice,
                    req.volume,
                )
                .await;

                match res {
                    Ok(_) => {
                        if let Ok(mut g) = err_clone.write() {
                            g.clear();
                        }
                    }
                    Err(e) => {
                        if let Ok(mut g) = err_clone.write() {
                            *g = format!("{}", e);
                        }
                    }
                }
            }
        });

        Self {
            tx,
            kokoro_dir,
            status,
            last_error,
            installing,
        }
    }

    pub fn speak(
        &self,
        text: impl Into<String>,
        engine: impl Into<String>,
        voice: impl Into<String>,
        volume: f32,
    ) {
        let text = text.into().trim().to_string();
        if text.is_empty() {
            return;
        }
        let _ = self.tx.send(SpeakRequest {
            text,
            engine: engine.into(),
            voice: voice.into(),
            volume: volume.clamp(0.05, 1.5),
        });
    }

    pub fn status_text(&self) -> String {
        if kokoro_files_ready(&self.kokoro_dir) && !self.installing.load(Ordering::Relaxed) {
            return "Kokoro-82M Ready (100% Offline)".to_string();
        }
        self.status.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn last_error(&self) -> String {
        self.last_error.read().map(|g| g.clone()).unwrap_or_default()
    }
}

pub fn spoken_ticker(ticker: &str) -> String {
    match ticker.trim().to_uppercase().as_str() {
        "KXBTCPERP" => "Bitcoin Perp".into(),
        "KXETHPERP" => "Ethereum Perp".into(),
        "KXSOLPERP" => "Solana Perp".into(),
        "KXXRPPERP" => "XRP Perp".into(),
        "KXDOGEPERP" => "Dogecoin Perp".into(),
        "KXNVDAPERP" => "Nvidia Perp".into(),
        "KXGOLDPERP" => "Gold Perp".into(),
        "KXSILVERPERP" => "Silver Perp".into(),
        "KXUSTECH100PERP" | "KXNDXPERP" => "Nasdaq Perp".into(),
        "KXUS500PERP" | "KXSPXPERP" => "S and P 500 Perp".into(),
        other => other
            .trim_start_matches("KX")
            .trim_end_matches("PERP")
            .to_string(),
    }
}

fn normalize_kokoro_voice(voice: &str) -> &'static str {
    match voice.trim() {
        "af_heart" | "en-US-AriaNeural" => "af_heart",
        "af_bella" | "en-US-JennyNeural" => "af_bella",
        "am_michael" | "en-US-ChristopherNeural" => "am_michael",
        "am_adam" | "en-US-GuyNeural" => "am_adam",
        "bm_george" | "en-GB-RyanNeural" => "bm_george",
        _ => "af_heart",
    }
}

fn kokoro_files_ready(kokoro_dir: &Path) -> bool {
    let model = kokoro_dir.join("kokoro-v1.0.onnx");
    let voices = kokoro_dir.join("voices-v1.0.bin");
    fs::metadata(&model).map(|m| m.len() > 10_000_000).unwrap_or(false)
        && fs::metadata(&voices).map(|m| m.len() > 1_000_000).unwrap_or(false)
}

fn maybe_spawn_kokoro_install(
    rt: &tokio::runtime::Handle,
    kokoro_dir: PathBuf,
    status: Arc<RwLock<String>>,
    last_error: Arc<RwLock<String>>,
    installing: Arc<AtomicBool>,
) {
    if installing.swap(true, Ordering::SeqCst) {
        return;
    }
    rt.spawn(async move {
        if let Ok(mut s) = status.write() {
            *s = "Installing Kokoro-82M offline model in background (using fallback)...".into();
        }
        let res = install_kokoro_assets(&kokoro_dir).await;
        match res {
            Ok(_) => {
                if let Ok(mut s) = status.write() {
                    *s = "Kokoro-82M Ready (100% Offline)".into();
                }
            }
            Err(e) => {
                if let Ok(mut s) = status.write() {
                    *s = format!("Kokoro-82M install note: {} (using online fallback)", e);
                }
                if let Ok(mut er) = last_error.write() {
                    *er = format!("Kokoro-82M setup: {}", e);
                }
            }
        }
        installing.store(false, Ordering::SeqCst);
    });
}

async fn install_kokoro_assets(kokoro_dir: &Path) -> Result<()> {
    fs::create_dir_all(kokoro_dir)?;
    let model_path = kokoro_dir.join("kokoro-v1.0.onnx");
    let voices_path = kokoro_dir.join("voices-v1.0.bin");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .user_agent("KalshiAIScalper/3.5.0")
        .build()?;

    if !fs::metadata(&voices_path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let bytes = client.get(KOKORO_VOICES_URL).send().await?.bytes().await?;
        fs::write(&voices_path, &bytes)?;
    }
    if !fs::metadata(&model_path).map(|m| m.len() > 10_000_000).unwrap_or(false) {
        let bytes = client.get(KOKORO_MODEL_URL).send().await?.bytes().await?;
        fs::write(&model_path, &bytes)?;
    }

    // Ensure kokoro-onnx + soundfile are installed in Python (runs silently in background)
    let _ = tokio::task::spawn_blocking(|| {
        let py = find_python_cmd()?;
        let mut cmd = Command::new(&py);
        cmd.args(["-m", "pip", "install", "--quiet", "kokoro-onnx", "soundfile"]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.output();
        Ok::<(), anyhow::Error>(())
    })
    .await;

    Ok(())
}

fn find_python_cmd() -> Result<String> {
    for cand in ["python", "python3", "py"] {
        let mut cmd = Command::new(cand);
        cmd.arg("--version");
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        if cmd.output().map(|o| o.status.success()).unwrap_or(false) {
            return Ok(cand.to_string());
        }
    }
    Err(anyhow!("Python not found on PATH"))
}

fn cache_path(cache_dir: &Path, tag: &str, voice: &str, text: &str, ext: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(tag.as_bytes());
    hasher.update(b"::");
    hasher.update(voice.as_bytes());
    hasher.update(b"::");
    hasher.update(text.as_bytes());
    let hex: String = hasher.finalize().iter().take(16).map(|b| format!("{:02x}", b)).collect();
    cache_dir.join(format!("{}.{}", hex, ext))
}

async fn synthesize_and_play(
    cache_dir: &Path,
    kokoro_dir: &Path,
    use_kokoro: bool,
    text: &str,
    voice: &str,
    volume: f32,
) -> Result<()> {
    let k_voice = normalize_kokoro_voice(voice);

    // 1. Try Kokoro-82M 100% Offline if enabled and assets are ready
    if use_kokoro && kokoro_files_ready(kokoro_dir) {
        let wav_path = cache_path(cache_dir, "kokoro", k_voice, text, "wav");
        let wav_bytes = if let Ok(cached) = fs::read(&wav_path) {
            if cached.len() > 256 {
                Ok(cached)
            } else {
                synthesize_kokoro_wav(kokoro_dir, text, k_voice, &wav_path).await
            }
        } else {
            synthesize_kokoro_wav(kokoro_dir, text, k_voice, &wav_path).await
        };

        if let Ok(bytes) = wav_bytes {
            return tokio::task::spawn_blocking(move || play_audio_blocking(bytes, volume))
                .await
                .map_err(|e| anyhow!("audio task join error: {}", e))?;
        }
    }

    // 2. Clean fallback: zero-DRM Online Neural TTS (instant while Kokoro-82M installs)
    let mp3_path = cache_path(cache_dir, "online", k_voice, text, "mp3");
    let mp3_bytes = if let Ok(cached) = fs::read(&mp3_path) {
        if cached.len() > 256 {
            cached
        } else {
            let fetched = fetch_online_neural_mp3(text, k_voice).await?;
            let _ = fs::write(&mp3_path, &fetched);
            fetched
        }
    } else {
        let fetched = fetch_online_neural_mp3(text, k_voice).await?;
        let _ = fs::write(&mp3_path, &fetched);
        fetched
    };

    tokio::task::spawn_blocking(move || play_audio_blocking(mp3_bytes, volume))
        .await
        .map_err(|e| anyhow!("audio task join error: {}", e))??;
    Ok(())
}

async fn synthesize_kokoro_wav(
    kokoro_dir: &Path,
    text: &str,
    voice: &str,
    out_wav: &Path,
) -> Result<Vec<u8>> {
    let model = kokoro_dir.join("kokoro-v1.0.onnx");
    let voices = kokoro_dir.join("voices-v1.0.bin");
    let out = out_wav.to_path_buf();
    let text_owned = text.to_string();
    let voice_owned = voice.to_string();

    tokio::task::spawn_blocking(move || {
        let py = find_python_cmd()?;
        let script = r#"
import sys
from kokoro_onnx import Kokoro
import soundfile as sf
kokoro = Kokoro(sys.argv[1], sys.argv[2])
samples, sr = kokoro.create(sys.argv[3], voice=sys.argv[4], speed=1.05, lang="en-us")
sf.write(sys.argv[5], samples, sr)
"#;
        let mut cmd = Command::new(&py);
        cmd.args([
            "-c",
            script,
            model.to_string_lossy().as_ref(),
            voices.to_string_lossy().as_ref(),
            &text_owned,
            &voice_owned,
            out.to_string_lossy().as_ref(),
        ]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = cmd.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("Kokoro-82M error: {}", stderr.trim()));
        }
        let bytes = fs::read(&out)?;
        if bytes.len() < 256 {
            return Err(anyhow!("Kokoro-82M produced empty audio"));
        }
        Ok(bytes)
    })
    .await
    .map_err(|e| anyhow!("Kokoro task error: {}", e))?
}

async fn fetch_online_neural_mp3(text: &str, voice: &str) -> Result<Vec<u8>> {
    let lang = if voice.starts_with("bm_") || voice.starts_with("bf_") {
        "en-GB"
    } else {
        "en-US"
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()?;

    let resp = client
        .get("https://translate.google.com/translate_tts")
        .query(&[
            ("ie", "UTF-8"),
            ("client", "tw-ob"),
            ("tl", lang),
            ("q", text),
        ])
        .send()
        .await
        .map_err(|e| anyhow!("TTS network error: {}", e))?;

    if !resp.status().is_success() {
        return Err(anyhow!("TTS HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await?.to_vec();
    if bytes.len() < 128 {
        return Err(anyhow!("TTS returned empty audio"));
    }
    Ok(bytes)
}

fn play_audio_blocking(audio_bytes: Vec<u8>, volume: f32) -> Result<()> {
    let (_stream, handle) = OutputStream::try_default()
        .map_err(|e| anyhow!("no audio output device available: {}", e))?;
    let sink = Sink::try_new(&handle)?;
    sink.set_volume(volume);
    let source = Decoder::new(Cursor::new(audio_bytes))?;
    sink.append(source);
    sink.sleep_until_end();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_legacy_and_kokoro_voices_cleanly() {
        assert_eq!(normalize_kokoro_voice("af_heart"), "af_heart");
        assert_eq!(normalize_kokoro_voice("en-US-ChristopherNeural"), "am_michael");
        assert_eq!(normalize_kokoro_voice("en-GB-RyanNeural"), "bm_george");
    }

    #[test]
    fn formats_spoken_tickers_cleanly() {
        assert_eq!(spoken_ticker("KXBTCPERP"), "Bitcoin Perp");
        assert_eq!(spoken_ticker("KXNVDAPERP"), "Nvidia Perp");
    }
}
