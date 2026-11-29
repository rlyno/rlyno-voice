use crate::audio_io::DecodedAudio;
use crate::dsp::{
    compute_waveform_peaks, estimate_noise_reduction_db, make_symmetric_hamming_window,
    make_vorbis_window, measure_loudness_gain, process_chunked_with_crossfade,
    resample_channel, ComplexSpectrum, KaldiFbankExtractor, StftEngine, ENGINE_CROSSFADE_LEN,
    ENGINE_SAMPLE_RATE,
};
use crate::models::{ensure_model_downloaded, EngineMode};
use anyhow::{anyhow, Result};
use ort::{
    environment::Environment,
    session::{
        builder::{AutoDevicePolicy, GraphOptimizationLevel},
        Session,
    },
    value::{Tensor, ValueType},
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use std::time::Instant;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

fn get_ort_env() -> Result<&'static Environment> {
    let res = ORT_ENV.get_or_init(|| {
        ort::init()
            .with_name("rlyno-voice")
            .build()
            .map_err(|e| format!("Gagal menginisialisasi ONNX Runtime: {e}"))
    });
    match res {
        Ok(env) => Ok(env),
        Err(msg) => Err(anyhow!("{msg}")),
    }
}

pub fn hardware_accelerator_label() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "Apple Silicon (CoreML / Accelerate NEON)"
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        "macOS Intel (CoreML / AVX2)"
    }
    #[cfg(target_os = "windows")]
    {
        "Windows (DirectML GPU / CPU SIMD)"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "ONNX Runtime CPU SIMD"
    }
}

fn build_ort_session(model_path: &Path, prefer_hw_ep: bool) -> Result<(Session, String)> {
    let env = get_ort_env()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8))
        .unwrap_or(4);

    // Explicitly set `AutoDevicePolicy::PreferCPU` as baseline so ORT 1.22+ does not
    // silently inject CoreML/NPU EPs on stateful/INT8 subgraphs with rank mismatches.
    let builder = Session::builder(env)
        .map_err(|e| anyhow!("Gagal membuat SessionBuilder ORT: {e}"))?
        .with_auto_device(AutoDevicePolicy::PreferCPU)
        .unwrap_or_else(|e| e.recover())
        .with_optimization_level(GraphOptimizationLevel::All)
        .unwrap_or_else(|e| e.recover())
        .with_intra_threads(threads)
        .unwrap_or_else(|e| e.recover());

    if prefer_hw_ep {
        #[cfg(target_os = "macos")]
        {
            if let Ok(mut hw_builder) = builder
                .clone()
                .with_execution_providers([ort::ep::CoreML::default().build()])
            {
                if let Ok(sess) = hw_builder.commit_from_file(model_path) {
                    return Ok((sess, "CoreML + CPU Fallback".to_string()));
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(mut hw_builder) = builder
                .clone()
                .with_execution_providers([ort::ep::DirectML::default().build()])
            {
                if let Ok(sess) = hw_builder.commit_from_file(model_path) {
                    return Ok((sess, "DirectML GPU + CPU Fallback".to_string()));
                }
            }
        }
    }

    let mut cpu_builder = builder;
    let sess = cpu_builder
        .commit_from_file(model_path)
        .map_err(|e| anyhow!("Gagal memuat model ONNX {}: {e}", model_path.display()))?;
    Ok((sess, format!("CPU SIMD ({threads} threads)")))
}

struct DpdfNetMeta {
    sample_rate: u32,
    n_fft: usize,
    hop_length: usize,
    window_length: usize,
    normalized: bool,
    center: bool,
    pad_reflect: bool,
    freq_bins: usize,
    state_size: usize,
    init_state: Vec<f32>,
}

pub struct DpdfNetRunner {
    session: Session,
    meta: DpdfNetMeta,
    stft: StftEngine,
    pub provider_name: String,
}

impl DpdfNetRunner {
    pub fn load(model_path: &Path) -> Result<Self> {
        // Stateful single-frame RNN/DPDFNet runs 10-25x faster on CPU SIMD without per-frame GPU dispatch latency
        let (session, provider_name) = build_ort_session(model_path, false)?;
        let meta = Self::parse_metadata(&session)?;
        let window = make_vorbis_window(meta.window_length);
        let stft = StftEngine {
            n_fft: meta.n_fft,
            hop_length: meta.hop_length,
            window,
            center: meta.center,
            pad_reflect: meta.pad_reflect,
            normalized: meta.normalized,
        };
        Ok(Self {
            session,
            meta,
            stft,
            provider_name,
        })
    }

    fn parse_metadata(session: &Session) -> Result<DpdfNetMeta> {
        let md = session
            .metadata()
            .map_err(|e| anyhow!("Gagal membaca metadata ONNX: {e}"))?;

        let read_usize = |key: &str, default: usize| -> usize {
            md.custom(key)
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(default)
        };
        let read_vec_f32 = |key: &str| -> Vec<f32> {
            md.custom(key)
                .map(|s| {
                    s.split(',')
                        .filter_map(|tok| tok.trim().parse::<f32>().ok())
                        .collect()
                })
                .unwrap_or_default()
        };

        let sample_rate = read_usize("sample_rate", ENGINE_SAMPLE_RATE as usize) as u32;
        let n_fft = read_usize("n_fft", 960);
        let hop_length = read_usize("hop_length", 480);
        let window_length = read_usize("window_length", n_fft);
        let normalized = read_usize("normalized", 0) != 0;
        let center = read_usize("center", 1) != 0;
        let pad_mode = md.custom("pad_mode").unwrap_or_else(|| "reflect".into());
        let pad_reflect = pad_mode.trim() == "reflect";
        let freq_bins = read_usize("freq_bins", n_fft / 2 + 1);

        let graph_state_size = session
            .inputs()
            .get(1)
            .and_then(|inp| match inp.dtype() {
                ValueType::Tensor { shape, .. } => shape.first().copied().map(|d| d.max(1) as usize),
                _ => None,
            })
            .unwrap_or(0);
        let state_size = read_usize("state_size", graph_state_size).max(graph_state_size);
        let erb_norm_state_size = read_usize("erb_norm_state_size", 0);
        let erb_norm_init = read_vec_f32("erb_norm_init");
        let spec_norm_init = read_vec_f32("spec_norm_init");

        if state_size == 0 {
            return Err(anyhow!("state_size model DPDFNet tidak valid"));
        }

        let mut init_state = vec![0.0f32; state_size];
        let erb_copy = erb_norm_init.len().min(state_size);
        init_state[..erb_copy].copy_from_slice(&erb_norm_init[..erb_copy]);
        let spec_offset = erb_norm_state_size.min(state_size);
        let spec_copy = spec_norm_init.len().min(state_size.saturating_sub(spec_offset));
        init_state[spec_offset..spec_offset + spec_copy]
            .copy_from_slice(&spec_norm_init[..spec_copy]);

        Ok(DpdfNetMeta {
            sample_rate,
            n_fft,
            hop_length,
            window_length,
            normalized,
            center,
            pad_reflect,
            freq_bins,
            state_size,
            init_state,
        })
    }

    pub fn process_channel_48k(
        &mut self,
        samples_48k: &[f32],
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(f32),
    ) -> Result<Vec<f32>> {
        let working: Vec<f32>;
        let input = if self.meta.sample_rate != ENGINE_SAMPLE_RATE {
            working = resample_channel(samples_48k, ENGINE_SAMPLE_RATE, self.meta.sample_rate);
            &working[..]
        } else {
            samples_48k
        };

        let noisy_stft = self.stft.forward(input);
        if noisy_stft.num_frames == 0 {
            return Ok(samples_48k.to_vec());
        }

        let num_bins = self.meta.freq_bins;
        let mut enhanced_stft = ComplexSpectrum {
            num_frames: noisy_stft.num_frames,
            num_bins,
            real: vec![0.0f32; noisy_stft.num_frames * num_bins],
            imag: vec![0.0f32; noisy_stft.num_frames * num_bins],
        };

        let mut state_vec = self.meta.init_state.clone();
        let mut frame_interleaved = vec![0.0f32; num_bins * 2];

        for f in 0..noisy_stft.num_frames {
            if f % 64 == 0 && cancel.load(Ordering::Relaxed) {
                return Err(anyhow!("Pemrosesan dibatalkan oleh pengguna"));
            }

            let base = f * num_bins;
            for k in 0..num_bins {
                frame_interleaved[2 * k] = noisy_stft.real[base + k];
                frame_interleaved[2 * k + 1] = noisy_stft.imag[base + k];
            }

            let spec_tensor = Tensor::from_array((
                [1usize, 1usize, num_bins, 2usize],
                frame_interleaved.clone().into_boxed_slice(),
            ))
            .map_err(|e| anyhow!("Gagal membuat tensor STFT: {e}"))?;

            let state_tensor = Tensor::from_array((
                [self.meta.state_size],
                state_vec.clone().into_boxed_slice(),
            ))
            .map_err(|e| anyhow!("Gagal membuat tensor state: {e}"))?;

            let outputs = self
                .session
                .run(ort::inputs![spec_tensor, state_tensor])
                .map_err(|e| anyhow!("Inferensi ONNX DPDFNet gagal pada frame {f}: {e}"))?;

            let (_, out_spec) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| anyhow!("Gagal membaca output spektrum: {e}"))?;
            let (_, out_state) = outputs[1]
                .try_extract_tensor::<f32>()
                .map_err(|e| anyhow!("Gagal membaca output state: {e}"))?;

            for k in 0..num_bins {
                enhanced_stft.real[base + k] = out_spec[2 * k];
                enhanced_stft.imag[base + k] = out_spec[2 * k + 1];
            }
            state_vec.copy_from_slice(&out_state[..self.meta.state_size]);

            if f % 100 == 0 || f + 1 == noisy_stft.num_frames {
                on_progress((f + 1) as f32 / noisy_stft.num_frames as f32);
            }
        }

        let raw_wave = self.stft.inverse(&enhanced_stft);
        // Compensate DPDFNet's exact 2-window lookahead (`ShiftWaveform(samples, window_length * 2)`)
        let shift = self.meta.window_length * 2;
        let mut aligned = vec![0.0f32; input.len()];
        if raw_wave.len() > shift {
            let avail = (raw_wave.len() - shift).min(input.len());
            aligned[..avail].copy_from_slice(&raw_wave[shift..shift + avail]);
        }

        if self.meta.sample_rate != ENGINE_SAMPLE_RATE {
            let mut back = resample_channel(&aligned, self.meta.sample_rate, ENGINE_SAMPLE_RATE);
            back.resize(samples_48k.len(), 0.0);
            Ok(back)
        } else {
            Ok(aligned)
        }
    }
}

pub struct MossFormer2Runner {
    session: Session,
    fbank: KaldiFbankExtractor,
    stft: StftEngine,
    window_frames: usize,
    window_samples: usize,
    pub provider_name: String,
}

impl MossFormer2Runner {
    pub fn load(model_path: &Path, prefer_hw_ep: bool) -> Result<Self> {
        // Note: `MossFormer2_SE_48K` is an INT8 dynamically-quantized Conformer (`ConvInteger` /
        // `DynamicQuantizeLinear`). On macOS, CoreML EP casts FP32 subgraphs to ANE FP16 (`max 65504`),
        // causing attention logit overflow to `NaN` and 32x slower CPU<->ANE copies than native ARM64 NEON.
        let use_hw = prefer_hw_ep && !cfg!(target_os = "macos");
        let (session, provider_name) = build_ort_session(model_path, use_hw)?;

        // Detect expected frame count from input shape `[1, T, 180]` (496 for 4.0s, 1871 for 15.0s)
        let window_frames = session
            .inputs()
            .first()
            .and_then(|inp| match inp.dtype() {
                ValueType::Tensor { shape, .. } => shape.get(1).copied(),
                _ => None,
            })
            .filter(|&d| d > 0)
            .map(|d| d as usize)
            .unwrap_or(496);

        let win_len = 1920usize;
        let hop_len = 384usize;
        let window_samples = win_len + (window_frames - 1) * hop_len;

        let stft = StftEngine {
            n_fft: win_len,
            hop_length: hop_len,
            window: make_symmetric_hamming_window(win_len),
            center: false,
            pad_reflect: false,
            normalized: false,
        };

        let mut runner = Self {
            session,
            fbank: KaldiFbankExtractor::new_48k_mossformer2(),
            stft,
            window_frames,
            window_samples,
            provider_name,
        };

        // Warmup with non-zero speech-band harmonic signal & verify finite outputs (catches FP16 NaN overflow)
        if use_hw {
            let probe: Vec<f32> = (0..window_samples)
                .map(|i| 0.15 * (2.0 * std::f32::consts::PI * 220.0 * (i as f32 / 48_000.0)).sin())
                .collect();
            let hw_valid = runner
                .infer_single_window(&probe)
                .map(|out| out.iter().all(|v| v.is_finite()))
                .unwrap_or(false);
            if !hw_valid {
                let (cpu_sess, cpu_name) = build_ort_session(model_path, false)?;
                runner.session = cpu_sess;
                runner.provider_name = cpu_name;
            }
        }

        Ok(runner)
    }

    fn infer_single_window(&mut self, chunk_48k: &[f32]) -> Result<Vec<f32>> {
        debug_assert_eq!(chunk_48k.len(), self.window_samples);
        let scaled: Vec<f32> = chunk_48k
            .iter()
            .map(|&x| if x.is_finite() { x * 32_768.0 } else { 0.0 })
            .collect();

        let (frames, features) = self.fbank.compute_features(&scaled);
        if frames != self.window_frames {
            return Err(anyhow!(
                "Jumlah frame fitur ({frames}) tidak cocok dengan input model ({})",
                self.window_frames
            ));
        }

        let feat_tensor =
            Tensor::from_array(([1usize, frames, 180usize], features.into_boxed_slice()))
                .map_err(|e| anyhow!("Gagal membuat tensor fitur MossFormer2: {e}"))?;

        let outputs = self
            .session
            .run(ort::inputs![feat_tensor])
            .map_err(|e| anyhow!("Inferensi ONNX MossFormer2 gagal: {e}"))?;

        let (_, mask_slice) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| anyhow!("Gagal membaca mask MossFormer2: {e}"))?;

        if mask_slice.iter().any(|v| !v.is_finite()) {
            return Err(anyhow!(
                "Akselerator menghasilkan nilai NaN pada mask spektral"
            ));
        }

        // Residual subtraction (`N = X * (1 - M)`, `clean = chunk - iSTFT(N)`)
        // so untouched clean speech harmonics retain 100% original time-domain fidelity.
        let noisy_spec = self.stft.forward(&scaled);
        let num_bins = noisy_spec.num_bins; // 961
        let mut residual_spec = ComplexSpectrum {
            num_frames: frames,
            num_bins,
            real: vec![0.0f32; frames * num_bins],
            imag: vec![0.0f32; frames * num_bins],
        };

        for f in 0..frames {
            let base = f * num_bins;
            for k in 0..num_bins {
                let m = mask_slice[base + k].clamp(0.0, 1.0);
                let noise_weight = 1.0 - m;
                residual_spec.real[base + k] = noisy_spec.real[base + k] * noise_weight;
                residual_spec.imag[base + k] = noisy_spec.imag[base + k] * noise_weight;
            }
        }

        let noise_scaled = self.stft.inverse(&residual_spec);
        let inv_scale = 1.0 / 32_768.0f32;
        let out: Vec<f32> = chunk_48k
            .iter()
            .zip(noise_scaled.iter())
            .map(|(&orig, &n)| {
                let s = orig - n * inv_scale;
                if s.is_finite() {
                    s
                } else {
                    orig
                }
            })
            .collect();

        Ok(out)
    }

    pub fn process_channel_48k(
        &mut self,
        samples_48k: &[f32],
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(f32),
    ) -> Result<Vec<f32>> {
        let crossfade = ENGINE_CROSSFADE_LEN.min(self.window_samples / 4);
        process_chunked_with_crossfade(
            samples_48k,
            self.window_samples,
            crossfade,
            |chunk| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(anyhow!("Pemrosesan dibatalkan oleh pengguna"));
                }
                self.infer_single_window(chunk)
            },
            |done, total| {
                on_progress(done as f32 / total.max(1) as f32);
            },
        )
    }
}

pub struct EngineManager {
    fast: Option<DpdfNetRunner>,
    studio: Option<MossFormer2Runner>,
}

impl Default for EngineManager {
    fn default() -> Self {
        Self {
            fast: None,
            studio: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnhancementResult {
    pub dry_48k: Vec<Vec<f32>>,
    pub clean_48k: Vec<Vec<f32>>,
    pub orig_sample_rate: u32,
    pub duration_secs: f32,
    pub dual_mono_optimized: bool,
    pub input_lufs: f64,
    pub noise_reduction_db: f32,
    pub processing_ms: u64,
    pub rtf: f32,
    pub accelerator_used: String,
    pub waveform_dry: Vec<f32>,
    pub waveform_clean: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnhanceOptions {
    pub mode: EngineMode,
    pub force_mono: bool,
    pub prefer_hw_accel: bool,
}

impl EngineManager {
    pub fn enhance_decoded(
        &mut self,
        decoded: &DecodedAudio,
        opts: &EnhanceOptions,
        cancel: &AtomicBool,
        mut on_stage_progress: impl FnMut(&str, f32),
    ) -> Result<EnhancementResult> {
        let started = Instant::now();
        let orig_sr = decoded.sample_rate;
        let duration_secs = decoded.duration_secs();

        // 1. Ensure ONNX model is ready locally
        on_stage_progress("Memeriksa model AI…", 0.02);
        let model_path = ensure_model_downloaded(opts.mode, |dl, tot| {
            let frac = if tot > 0 { dl as f32 / tot as f32 } else { 0.0 };
            on_stage_progress("Mengunduh model AI…", 0.02 + 0.12 * frac);
        })?;

        match opts.mode {
            EngineMode::Fast => {
                if self.fast.is_none() {
                    on_stage_progress("Memuat DPDFNet2 48kHz ke memori…", 0.15);
                    self.fast = Some(DpdfNetRunner::load(&model_path)?);
                }
            }
            EngineMode::Studio => {
                if self.studio.is_none() {
                    on_stage_progress("Memuat MossFormer2 48K Studio ke memori…", 0.15);
                    self.studio = Some(MossFormer2Runner::load(&model_path, opts.prefer_hw_accel)?);
                }
            }
        }

        // 2. Prepare channels & resample to 48,000 Hz (internal processing rate)
        on_stage_progress("Resampling presisi tinggi ke 48 kHz…", 0.18);
        let dual_mono = !opts.force_mono && decoded.is_dual_mono();
        let source_channels: Vec<Vec<f32>> = if opts.force_mono && decoded.num_channels() > 1 {
            let frames = decoded.num_frames();
            let inv = 1.0 / decoded.num_channels() as f32;
            let mut mono = vec![0.0f32; frames];
            for f in 0..frames {
                let mut sum = 0.0f32;
                for ch in &decoded.channels {
                    sum += ch[f];
                }
                mono[f] = sum * inv;
            }
            vec![mono]
        } else {
            decoded.channels.clone()
        };

        let dry_48k: Vec<Vec<f32>> = if dual_mono {
            let ch0 = resample_channel(&source_channels[0], orig_sr, ENGINE_SAMPLE_RATE);
            vec![ch0.clone(), ch0]
        } else {
            source_channels
                .iter()
                .map(|ch| resample_channel(ch, orig_sr, ENGINE_SAMPLE_RATE))
                .collect()
        };

        // 3. EBU R128 loudness normalization to ENGINE_TARGET_LUFS
        let (input_lufs, lufs_gain) = measure_loudness_gain(&dry_48k, ENGINE_SAMPLE_RATE);
        let inv_lufs_gain = if lufs_gain.abs() > 1e-6 {
            1.0 / lufs_gain
        } else {
            1.0
        };

        let channels_to_infer = if dual_mono { 1 } else { dry_48k.len() };
        let mut clean_48k = Vec::with_capacity(dry_48k.len());
        let mut accelerator_used = String::new();

        for ch_idx in 0..channels_to_infer {
            let normalized_in: Vec<f32> = dry_48k[ch_idx].iter().map(|&x| x * lufs_gain).collect();
            let ch_base = 0.22 + (ch_idx as f32 / channels_to_infer as f32) * 0.72;
            let ch_span = 0.72 / channels_to_infer as f32;

            let enhanced_norm = match opts.mode {
                EngineMode::Fast => {
                    let runner = self.fast.as_mut().unwrap();
                    accelerator_used = runner.provider_name.clone();
                    runner.process_channel_48k(&normalized_in, cancel, |p| {
                        on_stage_progress(
                            "Memurnikan suara (Fast 48kHz HR)…",
                            ch_base + ch_span * p,
                        );
                    })?
                }
                EngineMode::Studio => {
                    let runner = self.studio.as_mut().unwrap();
                    accelerator_used = runner.provider_name.clone();
                    runner.process_channel_48k(&normalized_in, cancel, |p| {
                        on_stage_progress(
                            "Menghapus gema & noise (Studio 48kHz)…",
                            ch_base + ch_span * p,
                        );
                    })?
                }
            };

            // Restore exact original loudness (`_vDSP_vsdiv` equivalent)
            let restored: Vec<f32> = enhanced_norm
                .into_iter()
                .map(|y| (y * inv_lufs_gain).clamp(-1.0, 1.0))
                .collect();
            clean_48k.push(restored);
        }

        if dual_mono && dry_48k.len() > 1 {
            let first = clean_48k[0].clone();
            while clean_48k.len() < dry_48k.len() {
                clean_48k.push(first.clone());
            }
        }

        on_stage_progress("Menghitung metrik akustik & gelombang…", 0.97);
        let noise_reduction_db =
            estimate_noise_reduction_db(&dry_48k[0], &clean_48k[0], ENGINE_SAMPLE_RATE);
        let waveform_dry = compute_waveform_peaks(&dry_48k, 220);
        let waveform_clean = compute_waveform_peaks(&clean_48k, 220);

        let processing_ms = started.elapsed().as_millis() as u64;
        let rtf = if duration_secs > 0.01 {
            (processing_ms as f32 / 1000.0) / duration_secs
        } else {
            0.0
        };
        on_stage_progress("Selesai", 1.0);

        Ok(EnhancementResult {
            dry_48k,
            clean_48k,
            orig_sample_rate: orig_sr,
            duration_secs,
            dual_mono_optimized: dual_mono,
            input_lufs,
            noise_reduction_db,
            processing_ms,
            rtf,
            accelerator_used,
            waveform_dry,
            waveform_clean,
        })
    }
}
