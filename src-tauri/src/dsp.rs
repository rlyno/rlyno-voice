use ebur128::{EbuR128, Mode};
use rustfft::{num_complex::Complex, FftPlanner};
use std::f32::consts::PI;

/// Internal processing sample rate. Every model in RLYNO-Voice runs at 48 kHz.
pub const ENGINE_SAMPLE_RATE: u32 = 48_000;
/// Loudness target applied before inference (EBU R128 broadcast reference level).
/// The original level is restored afterwards, so this only conditions the model input.
pub const ENGINE_TARGET_LUFS: f64 = -23.0;
/// Overlap between consecutive inference chunks: 0.4 s at 48 kHz.
pub const ENGINE_CROSSFADE_LEN: usize = 19_200;

/// Builds a raised-cosine (half-Hann) fade-in curve running from 0 to 1:
/// w_in(t) = 0.5 - 0.5 * cos(pi * t), t in [0, 1].
/// Its mirror image is exactly `1 - w_in`, so overlapping chunks of the same signal
/// sum back to unity gain.
pub fn make_raised_cosine_fade(length: usize) -> Vec<f32> {
    if length == 0 {
        return Vec::new();
    }
    if length == 1 {
        return vec![0.5];
    }
    let denom = (length - 1) as f64;
    (0..length)
        .map(|i| {
            let t = i as f64 / denom;
            (0.5 - 0.5 * (std::f64::consts::PI * t).cos()) as f32
        })
        .collect()
}

/// Processes arbitrarily long 48 kHz mono audio in overlapping chunks blended with
/// a raised-cosine crossfade so no clicks appear at chunk boundaries.
pub fn process_chunked_with_crossfade<F>(
    input: &[f32],
    chunk_len: usize,
    crossfade_len: usize,
    mut infer_chunk: F,
    mut on_progress: impl FnMut(usize, usize),
) -> anyhow::Result<Vec<f32>>
where
    F: FnMut(&[f32]) -> anyhow::Result<Vec<f32>>,
{
    if input.is_empty() {
        return Ok(Vec::new());
    }
    assert!(chunk_len > crossfade_len * 2);
    let hop = chunk_len - crossfade_len;
    let fade_in = make_raised_cosine_fade(crossfade_len);

    let total_chunks = if input.len() <= chunk_len {
        1
    } else {
        1 + (input.len() - chunk_len).div_ceil(hop)
    };

    let mut output = vec![0.0f32; input.len()];
    let mut chunk_buf = vec![0.0f32; chunk_len];

    for idx in 0..total_chunks {
        let start = idx * hop;
        let valid = (input.len().saturating_sub(start)).min(chunk_len);
        chunk_buf.fill(0.0);
        chunk_buf[..valid].copy_from_slice(&input[start..start + valid]);
        // Mirror-pad short tail to avoid abrupt zero step inside filterbanks
        if valid > 1 && valid < chunk_len {
            for p in valid..chunk_len {
                let mirror_offset = (p - valid + 1).min(valid - 1);
                chunk_buf[p] = chunk_buf[valid - 1 - mirror_offset];
            }
        }

        let enhanced = infer_chunk(&chunk_buf)?;
        if idx == 0 {
            output[start..start + valid].copy_from_slice(&enhanced[..valid]);
        } else {
            let overlap = valid.min(crossfade_len);
            for k in 0..overlap {
                let w_in = fade_in[k];
                let w_out = 1.0 - w_in;
                output[start + k] = output[start + k] * w_out + enhanced[k] * w_in;
            }
            if valid > overlap {
                output[start + overlap..start + valid]
                    .copy_from_slice(&enhanced[overlap..valid]);
            }
        }

        on_progress(idx + 1, total_chunks);
    }

    Ok(output)
}

/// Measures EBU R128 integrated loudness (LUFS) and returns `(measured_lufs, gain_to_target)`.
pub fn measure_loudness_gain(channels: &[Vec<f32>], sample_rate: u32) -> (f64, f32) {
    if channels.is_empty() || channels[0].is_empty() {
        return (-70.0, 1.0);
    }
    let ch_count = channels.len();
    let frames = channels[0].len();
    let Ok(mut meter) = EbuR128::new(ch_count as u32, sample_rate, Mode::I) else {
        return (ENGINE_TARGET_LUFS, 1.0);
    };

    let mut interleaved = Vec::with_capacity(frames.min(48_000) * ch_count);
    let mut offset = 0;
    while offset < frames {
        let end = (offset + 48_000).min(frames);
        interleaved.clear();
        for f in offset..end {
            for ch in channels {
                interleaved.push(ch[f]);
            }
        }
        let _ = meter.add_frames_f32(&interleaved);
        offset = end;
    }

    match meter.loudness_global() {
        Ok(lufs) if lufs.is_finite() && lufs > -65.0 => {
            let db_delta = ENGINE_TARGET_LUFS - lufs;
            let linear_gain = 10.0f64.powf(db_delta / 20.0).clamp(0.05, 32.0) as f32;
            (lufs, linear_gain)
        }
        _ => (-65.0, 1.0),
    }
}

/// Blends the original dry signal with the clean enhanced signal (residual subtraction):
/// out(t) = dry(t) - wet * (dry(t) - clean(t)) = (1 - wet) * dry(t) + wet * clean(t).
pub fn mix_wet_dry(dry: &[f32], clean: &[f32], wet: f32) -> Vec<f32> {
    let w = if wet.is_finite() {
        wet.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let dry_w = 1.0 - w;
    dry.iter()
        .zip(clean.iter())
        .map(|(&d, &c)| {
            let v = d * dry_w + c * w;
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else if d.is_finite() {
                d.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        })
        .collect()
}

/// Computes compact peak envelope (`num_buckets` values in `0.0..=1.0`) for UI waveform canvas.
pub fn compute_waveform_peaks(channels: &[Vec<f32>], num_buckets: usize) -> Vec<f32> {
    if channels.is_empty() || channels[0].is_empty() || num_buckets == 0 {
        return vec![0.0; num_buckets];
    }
    let frames = channels[0].len();
    let ch_inv = 1.0 / channels.len() as f32;
    let mut peaks = Vec::with_capacity(num_buckets);
    for b in 0..num_buckets {
        let start = (b * frames) / num_buckets;
        let end = (((b + 1) * frames) / num_buckets).max(start + 1).min(frames);
        let step = ((end - start) / 256).max(1);
        let mut max_abs = 0.0f32;
        let mut f = start;
        while f < end {
            let mut mono = 0.0f32;
            for ch in channels {
                mono += ch[f];
            }
            max_abs = max_abs.max((mono * ch_inv).abs());
            f += step;
        }
        peaks.push(max_abs.min(1.0));
    }
    peaks
}

/// Estimates broadband noise/reverb attenuation (dB) from the quietest 25% of frames
/// (where room reverb tails & background hiss dominate).
pub fn estimate_noise_reduction_db(dry: &[f32], clean: &[f32], sample_rate: u32) -> f32 {
    let win = ((sample_rate as usize) / 25).max(256); // 40 ms frames
    if dry.len() < win || clean.len() < win {
        return 0.0;
    }
    let n_frames = dry.len().min(clean.len()) / win;
    let mut frame_pairs: Vec<(f32, f32)> = (0..n_frames)
        .map(|i| {
            let s = i * win;
            let e_dry: f32 = dry[s..s + win].iter().map(|x| x * x).sum::<f32>() / win as f32;
            let e_cln: f32 = clean[s..s + win].iter().map(|x| x * x).sum::<f32>() / win as f32;
            (e_dry, e_cln)
        })
        .filter(|(d, _)| *d > 1e-10)
        .collect();

    if frame_pairs.is_empty() {
        return 0.0;
    }
    frame_pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let take_n = (frame_pairs.len() / 4).max(1);
    let sum_dry: f32 = frame_pairs[..take_n].iter().map(|p| p.0).sum();
    let sum_cln: f32 = frame_pairs[..take_n]
        .iter()
        .map(|p| if p.1.is_finite() && p.1 >= 0.0 { p.1 } else { p.0 })
        .sum();
    let db = 10.0 * ((sum_dry + 1e-12) / (sum_cln + 1e-12)).log10();
    if db.is_finite() {
        db.clamp(0.0, 60.0)
    } else {
        0.0
    }
}

/// High-precision 48-zero-crossing Blackman-Harris polyphase windowed-sinc resampler.
pub fn resample_channel(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if in_rate == out_rate || input.is_empty() {
        return input.to_vec();
    }

    let ratio = out_rate as f64 / in_rate as f64;
    let out_len = ((input.len() as f64) * ratio).round().max(1.0) as usize;

    let half_zeros: isize = 32;
    let phases: usize = 512;
    let cutoff = if ratio < 1.0 { 0.96 * ratio } else { 0.96 };
    let filter_scale = cutoff;
    let half_width = (half_zeros as f64 / cutoff).ceil() as isize;
    let taps_per_phase = (2 * half_width + 1) as usize;

    // Precompute polyphase Blackman-Harris windowed sinc table
    let mut table = vec![0.0f32; (phases + 1) * taps_per_phase];
    for p in 0..=phases {
        let frac = p as f64 / phases as f64;
        for (k_idx, k) in (-half_width..=half_width).enumerate() {
            let x = k as f64 - frac;
            let arg = x * cutoff;
            let sinc = if arg.abs() < 1e-9 {
                1.0
            } else {
                let pix = std::f64::consts::PI * arg;
                pix.sin() / pix
            };
            let norm = (x / half_width as f64).clamp(-1.0, 1.0);
            let w_pos = 0.5 * (norm + 1.0);
            let two_pi = 2.0 * std::f64::consts::PI * w_pos;
            // 4-term Blackman-Harris (>92 dB sidelobe suppression)
            let win = 0.35875 - 0.48829 * two_pi.cos() + 0.14128 * (2.0 * two_pi).cos()
                - 0.01168 * (3.0 * two_pi).cos();
            table[p * taps_per_phase + k_idx] = (sinc * win * filter_scale) as f32;
        }
    }

    let in_len = input.len() as isize;
    let step = in_rate as f64 / out_rate as f64;
    let mut output = Vec::with_capacity(out_len);

    for out_i in 0..out_len {
        let src_pos = out_i as f64 * step;
        let center = src_pos.floor() as isize;
        let frac = src_pos - center as f64;
        let p_float = frac * phases as f64;
        let p0 = (p_float as usize).min(phases - 1);
        let alpha = (p_float - p0 as f64) as f32;

        let row0 = &table[p0 * taps_per_phase..(p0 + 1) * taps_per_phase];
        let row1 = &table[(p0 + 1) * taps_per_phase..(p0 + 2) * taps_per_phase];

        let mut acc = 0.0f32;
        for (k_idx, k) in (-half_width..=half_width).enumerate() {
            let idx = center + k;
            if idx >= 0 && idx < in_len {
                let coeff = row0[k_idx] + alpha * (row1[k_idx] - row0[k_idx]);
                acc += input[idx as usize] * coeff;
            }
        }
        output.push(acc);
    }

    output
}

/// Vorbis STFT window matching `sherpa_onnx::MakeVorbisWindow`.
pub fn make_vorbis_window(window_length: usize) -> Vec<f32> {
    let half = window_length as f32 / 2.0;
    (0..window_length)
        .map(|i| {
            let s = (0.5 * PI * (i as f32 + 0.5) / half).sin();
            (0.5 * PI * s * s).sin()
        })
        .collect()
}

/// Symmetric Hamming window (`periodic = false`), matching `torch.hamming_window(N, periodic=False)`
/// and Kaldi `hamming` (`0.54 - 0.46 * cos(2*pi*n/(N-1))`).
pub fn make_symmetric_hamming_window(window_length: usize) -> Vec<f32> {
    if window_length <= 1 {
        return vec![1.0; window_length];
    }
    let denom = (window_length - 1) as f32;
    (0..window_length)
        .map(|i| 0.54 - 0.46 * (2.0 * PI * i as f32 / denom).cos())
        .collect()
}

pub struct ComplexSpectrum {
    pub num_frames: usize,
    pub num_bins: usize,
    pub real: Vec<f32>,
    pub imag: Vec<f32>,
}

/// General STFT / iSTFT matching `kaldi-native-fbank` (`knf::Stft` / `knf::IStft`) and `torch.stft`.
pub struct StftEngine {
    pub n_fft: usize,
    pub hop_length: usize,
    pub window: Vec<f32>,
    pub center: bool,
    pub pad_reflect: bool,
    pub normalized: bool,
}

impl StftEngine {
    pub fn forward(&self, samples: &[f32]) -> ComplexSpectrum {
        let padded: Vec<f32>;
        let data: &[f32] = if self.center {
            let pad = self.n_fft / 2;
            padded = pad_1d(samples, pad, self.pad_reflect);
            &padded
        } else {
            samples
        };

        let num_bins = self.n_fft / 2 + 1;
        if data.len() < self.n_fft {
            return ComplexSpectrum {
                num_frames: 0,
                num_bins,
                real: Vec::new(),
                imag: Vec::new(),
            };
        }

        let num_frames = 1 + (data.len() - self.n_fft) / self.hop_length;
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(self.n_fft);

        let mut real = vec![0.0f32; num_frames * num_bins];
        let mut imag = vec![0.0f32; num_frames * num_bins];
        let mut buf = vec![Complex::new(0.0f32, 0.0f32); self.n_fft];
        let mut scratch = vec![Complex::new(0.0f32, 0.0f32); fft.get_inplace_scratch_len()];
        let norm_scale = if self.normalized {
            1.0 / (self.n_fft as f32).sqrt()
        } else {
            1.0
        };

        for f in 0..num_frames {
            let start = f * self.hop_length;
            buf.fill(Complex::new(0.0, 0.0));
            for i in 0..self.window.len().min(self.n_fft) {
                buf[i].re = data[start + i] * self.window[i];
            }
            fft.process_with_scratch(&mut buf, &mut scratch);
            let base = f * num_bins;
            for k in 0..num_bins {
                real[base + k] = buf[k].re * norm_scale;
                imag[base + k] = if k == 0 || (self.n_fft % 2 == 0 && k == self.n_fft / 2) {
                    0.0
                } else {
                    buf[k].im * norm_scale
                };
            }
        }

        ComplexSpectrum {
            num_frames,
            num_bins,
            real,
            imag,
        }
    }

    pub fn inverse(&self, spec: &ComplexSpectrum) -> Vec<f32> {
        if spec.num_frames == 0 {
            return Vec::new();
        }
        let num_samples = self.n_fft + (spec.num_frames - 1) * self.hop_length;
        let mut samples = vec![0.0f32; num_samples];
        let mut denom = vec![0.0f32; num_samples];

        let mut planner = FftPlanner::<f32>::new();
        let ifft = planner.plan_fft_inverse(self.n_fft);
        let mut buf = vec![Complex::new(0.0f32, 0.0f32); self.n_fft];
        let mut scratch = vec![Complex::new(0.0f32, 0.0f32); ifft.get_inplace_scratch_len()];

        let in_scale = if self.normalized {
            (self.n_fft as f32).sqrt()
        } else {
            1.0
        };
        let inv_n = 1.0 / self.n_fft as f32;
        let win_len = self.window.len().min(self.n_fft);

        for f in 0..spec.num_frames {
            let base = f * spec.num_bins;
            buf[0] = Complex::new(spec.real[base] * in_scale, 0.0);
            if self.n_fft % 2 == 0 {
                buf[self.n_fft / 2] =
                    Complex::new(spec.real[base + self.n_fft / 2] * in_scale, 0.0);
            }
            let upper = if self.n_fft % 2 == 0 {
                self.n_fft / 2
            } else {
                spec.num_bins
            };
            for k in 1..upper {
                let re = spec.real[base + k] * in_scale;
                let im = spec.imag[base + k] * in_scale;
                buf[k] = Complex::new(re, im);
                buf[self.n_fft - k] = Complex::new(re, -im);
            }

            ifft.process_with_scratch(&mut buf, &mut scratch);

            let out_start = f * self.hop_length;
            for i in 0..win_len {
                let w = self.window[i];
                samples[out_start + i] += buf[i].re * inv_n * w;
                denom[out_start + i] += w * w;
            }
        }

        for i in 0..num_samples {
            if denom[i] > 1e-11 {
                samples[i] /= denom[i];
            }
        }

        if self.center && num_samples >= self.n_fft {
            let pad = self.n_fft / 2;
            samples[pad..num_samples - pad].to_vec()
        } else {
            samples
        }
    }
}

fn pad_1d(data: &[f32], pad: usize, reflect: bool) -> Vec<f32> {
    let mut ans = vec![0.0f32; data.len() + 2 * pad];
    ans[pad..pad + data.len()].copy_from_slice(data);
    if reflect && data.len() > 1 {
        let max_idx = data.len() - 1;
        for i in 0..pad {
            let left_src = (i + 1).min(max_idx);
            ans[pad - 1 - i] = data[left_src];
            let right_src = max_idx.saturating_sub(i + 1);
            ans[pad + data.len() + i] = data[right_src];
        }
    }
    ans
}

/// Kaldi Mel scale (`1127.0 * ln(1.0 + f / 700.0)`).
#[inline]
fn hz_to_kaldi_mel(hz: f32) -> f32 {
    1127.0 * (1.0 + hz / 700.0).ln()
}

/// Precomputed Kaldi 60-Mel filterbank + Delta/Delta-Delta extractor for `MossFormer2_SE_48K`.
/// Matches `torchaudio.compliance.kaldi.fbank(..., dither=0.0)` + `compute_deltas(win_length=5)` x2.
pub struct KaldiFbankExtractor {
    win_len: usize,
    hop_len: usize,
    padded_fft: usize,
    num_mels: usize,
    hamming: Vec<f32>,
    mel_filters: Vec<(usize, Vec<f32>)>,
}

impl KaldiFbankExtractor {
    pub fn new_48k_mossformer2() -> Self {
        let sample_rate = 48_000.0f32;
        let win_len = 1920usize; // 40 ms
        let hop_len = 384usize; // 8 ms
        let padded_fft = 2048usize; // round_to_power_of_two = true
        let num_mels = 60usize;
        let low_freq = 20.0f32;
        let high_freq = 24_000.0f32; // Nyquist

        // Kaldi Povey/Hamming: window_type="hamming" -> 0.54 - 0.46 * cos(2*pi*n/(N-1))
        let hamming = make_symmetric_hamming_window(win_len);

        let num_fft_bins = padded_fft / 2;
        let fft_bin_width = sample_rate / padded_fft as f32;
        let mel_low = hz_to_kaldi_mel(low_freq);
        let mel_high = hz_to_kaldi_mel(high_freq);
        let mel_delta = (mel_high - mel_low) / (num_mels + 1) as f32;

        let mut mel_filters = Vec::with_capacity(num_mels);
        for bin in 0..num_mels {
            let left_mel = mel_low + bin as f32 * mel_delta;
            let center_mel = mel_low + (bin + 1) as f32 * mel_delta;
            let right_mel = mel_low + (bin + 2) as f32 * mel_delta;

            let mut first_index = None;
            let mut weights = Vec::new();
            for i in 0..num_fft_bins {
                let freq = fft_bin_width * i as f32;
                let mel = hz_to_kaldi_mel(freq);
                if mel > left_mel && mel < right_mel {
                    let w = if mel <= center_mel {
                        (mel - left_mel) / (center_mel - left_mel)
                    } else {
                        (right_mel - mel) / (right_mel - center_mel)
                    };
                    if first_index.is_none() {
                        first_index = Some(i);
                    }
                    weights.push(w);
                } else if first_index.is_some() {
                    break;
                }
            }
            mel_filters.push((first_index.unwrap_or(0), weights));
        }

        Self {
            win_len,
            hop_len,
            padded_fft,
            num_mels,
            hamming,
            mel_filters,
        }
    }

    /// Computes `[num_frames, 180]` (`fbank` 60 + `delta` 60 + `delta_delta` 60) from `scaled_samples` (`x * 32768.0`).
    pub fn compute_features(&self, scaled_samples: &[f32]) -> (usize, Vec<f32>) {
        if scaled_samples.len() < self.win_len {
            return (0, Vec::new());
        }
        let num_frames = 1 + (scaled_samples.len() - self.win_len) / self.hop_len;
        let mut fbank = vec![0.0f32; num_frames * self.num_mels];

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(self.padded_fft);
        let mut fft_buf = vec![Complex::new(0.0f32, 0.0f32); self.padded_fft];
        let mut scratch = vec![Complex::new(0.0f32, 0.0f32); fft.get_inplace_scratch_len()];
        let mut frame = vec![0.0f32; self.win_len];
        let mut power = vec![0.0f32; self.padded_fft / 2 + 1];
        let eps = f32::EPSILON; // 1.1920929e-7 matching torch.finfo(torch.float32).eps

        for m in 0..num_frames {
            let start = m * self.hop_len;
            frame.copy_from_slice(&scaled_samples[start..start + self.win_len]);

            // 1. remove_dc_offset = true
            let mean = frame.iter().sum::<f32>() / self.win_len as f32;
            for v in &mut frame {
                *v -= mean;
            }

            // 2. preemphasis_coefficient = 0.97 (Kaldi replicates frame[0]: frame[0] *= (1 - 0.97))
            for i in (1..self.win_len).rev() {
                frame[i] -= 0.97 * frame[i - 1];
            }
            frame[0] -= 0.97 * frame[0];

            // 3. Window & zero-padded 2048-point FFT power spectrum
            fft_buf.fill(Complex::new(0.0, 0.0));
            for i in 0..self.win_len {
                fft_buf[i].re = frame[i] * self.hamming[i];
            }
            fft.process_with_scratch(&mut fft_buf, &mut scratch);
            for k in 0..=self.padded_fft / 2 {
                power[k] = fft_buf[k].re * fft_buf[k].re + fft_buf[k].im * fft_buf[k].im;
            }

            // 4. Mel energies + natural log
            let out_row = &mut fbank[m * self.num_mels..(m + 1) * self.num_mels];
            for (b, (offset, weights)) in self.mel_filters.iter().enumerate() {
                let mut sum = 0.0f32;
                for (j, &w) in weights.iter().enumerate() {
                    sum += w * power[offset + j];
                }
                out_row[b] = sum.max(eps).ln();
            }
        }

        let delta1 = compute_kaldi_deltas(&fbank, num_frames, self.num_mels);
        let delta2 = compute_kaldi_deltas(&delta1, num_frames, self.num_mels);

        let feat_dim = self.num_mels * 3;
        let mut features = vec![0.0f32; num_frames * feat_dim];
        for m in 0..num_frames {
            let dst = &mut features[m * feat_dim..(m + 1) * feat_dim];
            let s = m * self.num_mels;
            dst[0..self.num_mels].copy_from_slice(&fbank[s..s + self.num_mels]);
            dst[self.num_mels..2 * self.num_mels].copy_from_slice(&delta1[s..s + self.num_mels]);
            dst[2 * self.num_mels..3 * self.num_mels]
                .copy_from_slice(&delta2[s..s + self.num_mels]);
        }

        (num_frames, features)
    }
}

/// `torchaudio.functional.compute_deltas(..., win_length=5, mode="replicate")`:
/// n = 2, denom = 2 * (1^2 + 2^2) = 10.0.
fn compute_kaldi_deltas(spec: &[f32], num_frames: usize, num_bins: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; num_frames * num_bins];
    if num_frames == 0 {
        return out;
    }
    let inv_denom = 1.0 / 10.0f32;
    for t in 0..num_frames {
        let tm2 = t.saturating_sub(2);
        let tm1 = t.saturating_sub(1);
        let tp1 = (t + 1).min(num_frames - 1);
        let tp2 = (t + 2).min(num_frames - 1);

        let dst = &mut out[t * num_bins..(t + 1) * num_bins];
        for b in 0..num_bins {
            let num = -2.0 * spec[tm2 * num_bins + b] - spec[tm1 * num_bins + b]
                + spec[tp1 * num_bins + b]
                + 2.0 * spec[tp2 * num_bins + b];
            dst[b] = num * inv_denom;
        }
    }
    out
}
