//! Suara tersimpan. Setiap suara punya rekaman acuan (`<id>.wav`) dan keterangannya (`<id>.json`).
//! Contoh yang belum disimpan tinggal di `drafts/` dan dibersihkan saat aplikasi dibuka.

use crate::audio_io::{encode_wav_to_bytes, BitDepth};
use crate::dsp::ENGINE_SAMPLE_RATE;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceKind {
    Prompt,
    Sample,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub kind: VoiceKind,
    /// Deskripsi yang ditulis pengguna; kosong untuk suara dari sampel.
    pub description: String,
    /// Ucapan persis di rekaman acuan. Boleh kosong untuk suara dari sampel.
    pub transcript: String,
    pub duration_secs: f32,
    pub created_at: u64,
}

pub struct VoiceStore {
    root: PathBuf,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!("v{:x}-{:x}", now_ms(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Id datang dari tampilan, jadi dipastikan tidak bisa menunjuk ke berkas lain.
fn check_id(id: &str) -> Result<()> {
    if !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(())
    } else {
        Err(anyhow!("Suara tidak dikenal"))
    }
}

pub fn check_consent(consent: bool) -> Result<()> {
    if consent {
        Ok(())
    } else {
        Err(anyhow!("Centang dulu pernyataan bahwa Anda berhak memakai suara ini"))
    }
}

fn clean_line(text: &str, max: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(max).collect()
}

fn read_voice(dir: &Path, id: &str) -> Result<Voice> {
    let raw = fs::read(dir.join(format!("{id}.json"))).map_err(|_| anyhow!("Suara tidak ditemukan"))?;
    serde_json::from_slice(&raw).context("Keterangan suara rusak")
}

fn write_voice(dir: &Path, voice: &Voice) -> Result<()> {
    let tmp = dir.join(format!("{}.json.tmp", voice.id));
    fs::write(&tmp, serde_json::to_vec_pretty(voice)?)?;
    fs::rename(tmp, dir.join(format!("{}.json", voice.id)))?;
    Ok(())
}

impl VoiceStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn default_root() -> PathBuf {
        dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("dev.rlyno.voice")
            .join("voices")
    }

    fn drafts(&self) -> PathBuf {
        self.root.join("drafts")
    }

    pub fn clear_drafts(&self) {
        let _ = fs::remove_dir_all(self.drafts());
    }

    pub fn list(&self) -> Vec<Voice> {
        let mut voices: Vec<Voice> = fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let id = path.file_stem()?.to_str()?.to_string();
                (path.extension()? == "json" && self.root.join(format!("{id}.wav")).is_file())
                    .then(|| read_voice(&self.root, &id).ok())
                    .flatten()
            })
            .collect();
        voices.sort_by_key(|v| std::cmp::Reverse(v.created_at));
        voices
    }

    /// Suara tersimpan beserta lokasi rekaman acuannya.
    pub fn get(&self, id: &str) -> Result<(Voice, PathBuf)> {
        check_id(id)?;
        let voice = read_voice(&self.root, id)?;
        let wav = self.root.join(format!("{id}.wav"));
        if !wav.is_file() {
            return Err(anyhow!("Rekaman acuan suara ini hilang"));
        }
        Ok((voice, wav))
    }

    /// Contoh yang belum disimpan, untuk dicoba dengan teks lain.
    pub fn get_draft(&self, id: &str) -> Result<(Voice, PathBuf)> {
        check_id(id)?;
        let dir = self.drafts();
        let wav = dir.join(format!("{id}.wav"));
        Ok((read_voice(&dir, id)?, wav))
    }

    /// Rekaman acuan dari suara tersimpan atau contoh sementara.
    pub fn audio(&self, id: &str) -> Result<Vec<u8>> {
        check_id(id)?;
        let name = format!("{id}.wav");
        fs::read(self.root.join(&name))
            .or_else(|_| fs::read(self.drafts().join(&name)))
            .map_err(|_| anyhow!("Rekaman suara tidak ditemukan"))
    }

    pub fn add_draft(&self, kind: VoiceKind, description: &str, transcript: &str, audio: &[f32]) -> Result<Voice> {
        fs::create_dir_all(self.drafts())?;
        let voice = Voice {
            id: new_id(),
            name: String::new(),
            kind,
            description: description.to_string(),
            transcript: transcript.to_string(),
            duration_secs: audio.len() as f32 / ENGINE_SAMPLE_RATE as f32,
            created_at: now_ms(),
        };
        let wav = encode_wav_to_bytes(&[audio.to_vec()], ENGINE_SAMPLE_RATE, BitDepth::Int16)?;
        fs::write(self.drafts().join(format!("{}.wav", voice.id)), wav)?;
        write_voice(&self.drafts(), &voice)?;
        Ok(voice)
    }

    /// Mengunci contoh menjadi suara tetap. Suara dari sampel butuh pernyataan izin.
    pub fn save_draft(&self, id: &str, name: &str, transcript: Option<&str>, consent: bool) -> Result<Voice> {
        check_id(id)?;
        let mut voice = read_voice(&self.drafts(), id)?;
        voice.name = clean_line(name, 40);
        if voice.name.is_empty() {
            return Err(anyhow!("Beri nama suara ini dulu"));
        }
        if voice.kind == VoiceKind::Sample {
            check_consent(consent)?;
            voice.transcript = clean_line(transcript.unwrap_or(""), 1000);
        }
        voice.created_at = now_ms();
        let wav = format!("{id}.wav");
        fs::rename(self.drafts().join(&wav), self.root.join(&wav))?;
        write_voice(&self.root, &voice)?;
        let _ = fs::remove_file(self.drafts().join(format!("{id}.json")));
        Ok(voice)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        check_id(id)?;
        fs::remove_file(self.root.join(format!("{id}.json"))).map_err(|_| anyhow!("Suara tidak ditemukan"))?;
        let _ = fs::remove_file(self.root.join(format!("{id}.wav")));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> VoiceStore {
        let root = std::env::temp_dir().join(format!("rlyno-voices-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        VoiceStore::new(root)
    }

    #[test]
    fn draft_is_hidden_until_saved_then_deletable() {
        let s = store("flow");
        assert!(s.list().is_empty());
        let d = s.add_draft(VoiceKind::Prompt, "pria hangat", "Halo.", &[0.1; 4800]).unwrap();
        assert!(s.list().is_empty() && s.get(&d.id).is_err());
        assert!(!s.audio(&d.id).unwrap().is_empty());
        assert!(s.save_draft(&d.id, "  ", None, false).is_err());
        let v = s.save_draft(&d.id, " Budi  Hangat ", None, false).unwrap();
        assert_eq!((v.name.as_str(), v.transcript.as_str()), ("Budi Hangat", "Halo."));
        s.clear_drafts();
        assert_eq!(s.list().len(), 1);
        assert!(s.get(&v.id).unwrap().1.is_file());
        s.delete(&v.id).unwrap();
        assert!(s.list().is_empty() && s.audio(&v.id).is_err());
    }

    #[test]
    fn sample_voice_requires_consent() {
        let s = store("izin");
        let d = s.add_draft(VoiceKind::Sample, "", "", &[0.1; 4800]).unwrap();
        assert!(s.save_draft(&d.id, "Saya", Some("halo"), false).is_err());
        assert!(s.list().is_empty());
        assert_eq!(s.save_draft(&d.id, "Saya", Some(" halo\n dunia "), true).unwrap().transcript, "halo dunia");
    }

    #[test]
    fn ids_cannot_escape_the_folder() {
        let s = store("id");
        for bad in ["", "../x", "a/b", "..", "a.b", "a\\b"] {
            assert!(s.get(bad).is_err() && s.audio(bad).is_err() && s.delete(bad).is_err());
        }
    }
}
