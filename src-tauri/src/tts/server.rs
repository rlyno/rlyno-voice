//! Menjalankan `audiocpp_server` sebagai proses anak di 127.0.0.1 dan meminta sintesis darinya.
//! Model dilepas dari memori setelah menganggur; prosesnya dimatikan saat aplikasi ditutup.

use super::install::{engine_dir, model_path, server_path, tts_dir, CANCELLED};
use anyhow::{anyhow, Context, Result};
use serde_json::json;
use std::fs::{self, File};
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const IDLE_UNLOAD_MS: u64 = 5 * 60 * 1000;
const START_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_AUDIO_BYTES: u64 = 200 * 1024 * 1024;

pub struct Reference<'a> {
    pub wav: &'a Path,
    pub transcript: &'a str,
}

#[derive(Default)]
pub struct VoiceServer {
    running: Mutex<Option<(Child, u16)>>,
    /// Satu sintesis sekaligus: model memakai beberapa GB memori.
    busy: Mutex<()>,
    /// Naik setiap kali dibatalkan, supaya permintaan yang terputus tahu penyebabnya.
    cancels: AtomicU64,
}

fn pid_file() -> std::path::PathBuf {
    tts_dir().join("server.pid")
}

/// Mematikan mesin yang tertinggal bila aplikasi sebelumnya berhenti mendadak. Hanya proses yang
/// perintahnya memang mesin milik aplikasi ini.
pub fn kill_leftover() {
    let Some(pid) = fs::read_to_string(pid_file()).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
        return;
    };
    let command = Command::new("/bin/ps").args(["-p", &pid.to_string(), "-o", "command="]).output();
    if command.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&*server_path().to_string_lossy())) {
        let _ = Command::new("/bin/kill").arg(pid.to_string()).status();
    }
    let _ = fs::remove_file(pid_file());
}

impl VoiceServer {
    fn alive_port(&self) -> Option<u16> {
        let mut guard = self.running.lock().ok()?;
        let (child, port) = guard.as_mut()?;
        let port = *port;
        if matches!(child.try_wait(), Ok(None)) {
            return Some(port);
        }
        *guard = None;
        None
    }

    fn ensure_started(&self, started_at: u64) -> Result<u16> {
        if let Some(port) = self.alive_port() {
            return Ok(port);
        }
        kill_leftover();
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let config = tts_dir().join("server.json");
        fs::write(
            &config,
            serde_json::to_vec(&json!({
                "host": "127.0.0.1",
                "port": port,
                "backend": "metal",
                "ui": false,
                "idle_unload_ms": IDLE_UNLOAD_MS,
                "models": [{ "id": "vox", "family": "voxcpm2", "path": model_path(), "task": "tts", "mode": "offline" }],
            }))?,
        )?;
        let log = File::create(tts_dir().join("server.log"))?;
        let child = Command::new(server_path())
            .arg("--config")
            .arg(&config)
            .current_dir(engine_dir())
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .context("Mesin suara tidak bisa dijalankan. Hapus lalu pasang lagi lewat Unduhan.")?;
        let _ = fs::write(pid_file(), child.id().to_string());
        *self.running.lock().map_err(|_| anyhow!("Mesin suara bermasalah"))? = Some((child, port));

        let began = Instant::now();
        while began.elapsed() < START_TIMEOUT {
            if self.cancels.load(Ordering::SeqCst) != started_at {
                self.stop();
                return Err(anyhow!(CANCELLED));
            }
            if self.alive_port().is_none() {
                return Err(anyhow!("Mesin suara berhenti saat dinyalakan. Tutup aplikasi lain yang berat, lalu coba lagi."));
            }
            let health = ureq::get(&format!("http://127.0.0.1:{port}/health")).timeout(Duration::from_secs(2)).call();
            if health.is_ok() {
                return Ok(port);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        self.stop();
        Err(anyhow!("Mesin suara terlalu lama menyala. Coba lagi."))
    }

    /// Mengembalikan WAV mentah dari mesin.
    pub fn synthesize(&self, input: &str, reference: Option<Reference>, seed: u32) -> Result<Vec<u8>> {
        let started_at = self.cancels.load(Ordering::SeqCst);
        let _busy = self.busy.lock().map_err(|_| anyhow!("Mesin suara bermasalah"))?;
        if self.cancels.load(Ordering::SeqCst) != started_at {
            return Err(anyhow!(CANCELLED));
        }
        let port = self.ensure_started(started_at)?;
        let mut body = json!({ "model": "vox", "input": input, "seed": seed, "response_format": "wav" });
        if let Some(r) = reference {
            body["voice_ref"] = json!(r.wav);
            if !r.transcript.is_empty() {
                body["reference_text"] = json!(r.transcript);
                body["options"] = json!({ "ultimate_clone": "true" });
            }
        }
        let result = ureq::post(&format!("http://127.0.0.1:{port}/v1/audio/speech"))
            .set("content-type", "application/json")
            .timeout(Duration::from_secs(15 * 60))
            .send_string(&body.to_string());
        let read = result.map_err(anyhow::Error::from).and_then(|response| {
            let mut bytes = Vec::new();
            response.into_reader().take(MAX_AUDIO_BYTES).read_to_end(&mut bytes)?;
            Ok(bytes)
        });
        read.map_err(|e| {
            if self.cancels.load(Ordering::SeqCst) != started_at {
                return anyhow!(CANCELLED);
            }
            let detail = match e.downcast::<ureq::Error>() {
                Ok(ureq::Error::Status(_, r)) => r.into_string().unwrap_or_default().chars().take(300).collect(),
                Ok(other) => other.to_string(),
                Err(other) => other.to_string(),
            };
            anyhow!("Suara gagal dibuat. Coba lagi. ({detail})")
        })
    }

    /// Membatalkan sintesis yang berjalan. Mesin dimatikan, lalu menyala lagi saat dibutuhkan.
    pub fn cancel(&self) {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.stop();
    }

    pub fn stop(&self) {
        let running = self.running.lock().ok().and_then(|mut g| g.take());
        if let Some((mut child, _)) = running {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(pid_file());
        }
    }
}

impl Drop for VoiceServer {
    fn drop(&mut self) {
        self.stop();
    }
}
