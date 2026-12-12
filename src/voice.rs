use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use rodio::{Decoder, OutputStream, Sink};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const CHROMIUM_FULL_VERSION: &str = "155.0.4283.45";
const SEC_MS_GEC_VERSION: &str = "1-155.0.4283.45";
const WIN_EPOCH_OFFSET_SECS: u64 = 11_644_473_600;

pub const AVAILABLE_VOICES: &[(&str, &str)] = &[
    ("en-US-ChristopherNeural", "Christopher (US Male — Crisp Desk)"),
    ("en-US-AriaNeural", "Aria (US Female — Smooth Studio)"),
    ("en-US-GuyNeural", "Guy (US Male — Warm Studio)"),
    ("en-US-JennyNeural", "Jenny (US Female — Clear)"),
    ("en-GB-RyanNeural", "Ryan (UK Male — Studio)"),
];

#[derive(Debug, Clone)]
struct SpeakRequest {
    text: String,
    voice: String,
    volume: f32,
}

#[derive(Clone)]
pub struct VoiceEngine {
    tx: mpsc::UnboundedSender<SpeakRequest>,
    last_error: std::sync::Arc<std::sync::RwLock<String>>,
}

impl VoiceEngine {
    pub fn spawn(rt: &tokio::runtime::Handle, data_dir: &Path) -> Self {
        let cache_dir = data_dir.join("voice_cache");
        let _ = fs::create_dir_all(&cache_dir);
        let (tx, mut rx) = mpsc::unbounded_channel::<SpeakRequest>();
        let last_error = std::sync::Arc::new(std::sync::RwLock::new(String::new()));
        let err_clone = last_error.clone();

        rt.spawn(async move {
            while let Some(mut req) = rx.recv().await {
                // If multiple alerts queued up during a burst, drain stale intermediate ones so alerts stay fresh
                while rx.len() > 2 {
                    if let Ok(newer) = rx.try_recv() {
                        req = newer;
                    } else {
                        break;
                    }
                }
                match synthesize_and_play(&cache_dir, &req.text, &req.voice, req.volume).await {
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

        Self { tx, last_error }
    }

    pub fn speak(&self, text: impl Into<String>, voice: impl Into<String>, volume: f32) {
        let text = text.into().trim().to_string();
        if text.is_empty() {
            return;
        }
        let _ = self.tx.send(SpeakRequest {
            text,
            voice: voice.into(),
            volume: volume.clamp(0.05, 1.5),
        });
    }

    #[allow(dead_code)]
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

fn generate_sec_ms_gec(unix_secs: u64) -> String {
    let mut ticks = unix_secs + WIN_EPOCH_OFFSET_SECS;
    ticks -= ticks % 300;
    let filetime_ticks = ticks * 10_000_000;
    let payload = format!("{}{}", filetime_ticks, TRUSTED_CLIENT_TOKEN);
    let mut hasher = Sha256::new();
    hasher.update(payload.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02X}", b)).collect()
}

fn cache_path(cache_dir: &Path, voice: &str, text: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(voice.as_bytes());
    hasher.update(b"::");
    hasher.update(text.as_bytes());
    let hex: String = hasher.finalize().iter().take(16).map(|b| format!("{:02x}", b)).collect();
    cache_dir.join(format!("{}.mp3", hex))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

async fn synthesize_and_play(
    cache_dir: &Path,
    text: &str,
    voice: &str,
    volume: f32,
) -> Result<()> {
    let voice = if voice.trim().is_empty() {
        "en-US-ChristopherNeural"
    } else {
        voice.trim()
    };
    let path = cache_path(cache_dir, voice, text);

    let mp3_bytes = if let Ok(cached) = fs::read(&path) {
        if cached.len() > 256 {
            cached
        } else {
            fetch_edge_neural_mp3(text, voice).await?
        }
    } else {
        let fetched = fetch_edge_neural_mp3(text, voice).await?;
        let _ = fs::write(&path, &fetched);
        fetched
    };

    tokio::task::spawn_blocking(move || play_mp3_blocking(mp3_bytes, volume))
        .await
        .map_err(|e| anyhow!("audio task join error: {}", e))??;
    Ok(())
}

async fn fetch_edge_neural_mp3(text: &str, voice: &str) -> Result<Vec<u8>> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let gec = generate_sec_ms_gec(now_secs);
    let conn_id = Uuid::new_v4().simple().to_string();

    // Primary: new 2026 api.msedgeservices.com endpoint (bypasses legacy speech.platform.bing.com 403)
    let primary_url = format!(
        "wss://api.msedgeservices.com/tts/cognitiveservices/websocket/v1?Ocp-Apim-Subscription-Key={}&ConnectionId={}",
        TRUSTED_CLIENT_TOKEN, conn_id
    );
    // Fallback: legacy speech.platform.bing.com endpoint
    let fallback_url = format!(
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={}&Sec-MS-GEC={}&Sec-MS-GEC-Version={}&ConnectionId={}",
        TRUSTED_CLIENT_TOKEN, gec, SEC_MS_GEC_VERSION, conn_id
    );

    match fetch_from_ws_url(&primary_url, text, voice).await {
        Ok(audio) => Ok(audio),
        Err(primary_err) => fetch_from_ws_url(&fallback_url, text, voice)
            .await
            .map_err(|fb_err| anyhow!("Primary TTS failed ({}); fallback failed ({})", primary_err, fb_err)),
    }
}

async fn fetch_from_ws_url(url: &str, text: &str, voice: &str) -> Result<Vec<u8>> {
    let mut req = url.into_client_request()?;
    let muid = Uuid::new_v4().simple().to_string().to_uppercase();
    let ua = format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{} Safari/537.36 Edg/{}",
        CHROMIUM_FULL_VERSION, CHROMIUM_FULL_VERSION
    );
    req.headers_mut()
        .insert("User-Agent", HeaderValue::from_str(&ua)?);
    req.headers_mut().insert(
        "Origin",
        HeaderValue::from_static("chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold"),
    );
    req.headers_mut()
        .insert("Cookie", HeaderValue::from_str(&format!("muid={};", muid))?);
    req.headers_mut()
        .insert("Accept-Language", HeaderValue::from_static("en-US,en;q=0.9"));

    let (mut ws, _) = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| anyhow!("Edge Neural TTS connect timeout"))??;

    let ts = chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)");
    let config_msg = format!(
        "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
         {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}",
        ts
    );
    ws.send(Message::Text(config_msg.into())).await?;

    let req_id = Uuid::new_v4().simple().to_string();
    let ssml = format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'>\
         <voice name='{}'><prosody pitch='+0Hz' rate='+6%' volume='+0%'>{}</prosody></voice></speak>",
        voice,
        xml_escape(text)
    );
    let ssml_msg = format!(
        "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\r\n\r\n{}",
        req_id, ts, ssml
    );
    ws.send(Message::Text(ssml_msg.into())).await?;

    let mut audio: Vec<u8> = Vec::with_capacity(24 * 1024);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    while tokio::time::Instant::now() < deadline {
        let next_msg = tokio::time::timeout(std::time::Duration::from_secs(6), ws.next()).await;
        match next_msg {
            Ok(Some(Ok(Message::Binary(bin)))) => {
                if bin.len() >= 2 {
                    let hdr_len = u16::from_be_bytes([bin[0], bin[1]]) as usize;
                    let audio_start = 2 + hdr_len;
                    if audio_start < bin.len() {
                        audio.extend_from_slice(&bin[audio_start..]);
                    }
                }
            }
            Ok(Some(Ok(Message::Text(txt)))) => {
                if txt.contains("Path:turn.end") {
                    break;
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
            Ok(Some(Err(e))) => return Err(anyhow!("Edge TTS ws error: {}", e)),
            Err(_) => break,
            _ => {}
        }
    }
    let _ = ws.close(None).await;

    if audio.len() < 128 {
        return Err(anyhow!("Edge Neural TTS returned empty audio"));
    }
    Ok(audio)
}

fn play_mp3_blocking(mp3_bytes: Vec<u8>, volume: f32) -> Result<()> {
    let (_stream, handle) = OutputStream::try_default()
        .map_err(|e| anyhow!("no audio output device available: {}", e))?;
    let sink = Sink::try_new(&handle)?;
    sink.set_volume(volume);
    let source = Decoder::new(Cursor::new(mp3_bytes))?;
    sink.append(source);
    sink.sleep_until_end();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_64_char_uppercase_sec_ms_gec() {
        let tok = generate_sec_ms_gec(1_730_000_000);
        assert_eq!(tok.len(), 64);
        assert!(tok.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }

    #[test]
    fn formats_spoken_tickers_cleanly() {
        assert_eq!(spoken_ticker("KXBTCPERP"), "Bitcoin Perp");
        assert_eq!(spoken_ticker("KXNVDAPERP"), "Nvidia Perp");
    }
}
