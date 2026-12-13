#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod engine;
mod kalshi;
mod ledger;
mod ollama;
mod strategy;
mod tv_server;
mod ui;
mod updater;
mod voice;

use config::ConfigStore;
use engine::{Engine, APP_VERSION};
use ledger::Ledger;
use std::path::PathBuf;

fn resolve_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let dir = parent.join("data");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
    }
    PathBuf::from("data")
}

fn main() -> eframe::Result<()> {
    updater::cleanup_old_binary();

    let data_dir = resolve_data_dir();
    let cfg_store = ConfigStore::load_or_create(&data_dir).expect("failed to initialize config");
    let cfg = cfg_store.get();
    let ledger =
        Ledger::load_or_create(&data_dir, cfg.starting_bankroll_usd).expect("failed to initialize ledger");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("failed to start tokio runtime");

    let voice = voice::VoiceEngine::spawn(rt.handle(), &data_dir);
    let eng = Engine::new(cfg_store, ledger, Some(voice));
    eng.spawn_background_tasks(rt.handle());
    if let Some(listener) = tv_server::bind_sync() {
        rt.spawn(tv_server::serve(eng.clone(), listener));
    }

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title(format!(
            "Kalshi Perps AI Scalper v{} — Native Desktop Terminal",
            APP_VERSION
        ))
        .with_inner_size([1440.0, 880.0])
        .with_min_inner_size([1120.0, 680.0]);

    if let Some(ws) = ui::load_window_state(&data_dir) {
        if ws.width >= 800.0 && ws.height >= 500.0 {
            viewport = viewport.with_inner_size([ws.width, ws.height]);
        }
        if ws.x.is_finite() && ws.y.is_finite() {
            viewport = viewport.with_position([ws.x, ws.y]);
        }
        // Note: Maximize is applied on frame 2 inside ScalperApp so Windows places the window on the saved secondary monitor first!
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let eng_close = eng.clone();
    let rt_handle = rt.handle().clone();
    let res = eframe::run_native(
        "Kalshi Perps AI Scalper",
        native_options,
        Box::new(move |cc| Ok(Box::new(ui::ScalperApp::new(cc, eng, rt_handle, data_dir)))),
    );
    eng_close.stop_all_tasks();
    res
}
