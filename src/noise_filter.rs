/// Two-stage noise filter pipeline:
///
/// 1. **Noise Gate** – hard-mutes frames whose RMS is below `noise_threshold`.
///    Prevents continuous background hiss from being transmitted at all.
///
/// 2. **Spectral Subtraction (Wiener-style)** – estimates the noise floor from
///    silent frames and subtracts it from every DFT bin.  Uses a simple
///    overlap-add FFT in f32 arithmetic (no external FFT crate needed).
///
/// All processing is done in-place on 20 ms frames of mono f32 PCM @ 48 kHz.

#[derive(Clone, Copy, Debug)]
pub struct FilterConfig {
    /// RMS level below which a frame is considered silence (0.0–1.0).
    pub noise_threshold: f32,
    /// Fraction of estimated noise spectrum to subtract (0.0–1.0).
    pub noise_reduction: f32,
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            noise_threshold: 0.02,
            noise_reduction: 0.0, // gate-only by default; use --noise-reduction 0.6 to enable spectral subtraction
        }
    }
}

pub struct NoiseFilter {
    cfg: FilterConfig,
    /// Running estimate of the noise power spectrum (per DFT bin).
    noise_profile: Vec<f32>,
    /// How many silent frames have been averaged into noise_profile.
    profile_frames: u32,
    /// Frames to collect for initial noise profile calibration.
    calibration_frames: u32,
}

impl NoiseFilter {
    pub fn new(cfg: FilterConfig) -> Self {
        // We work on frames of 960 samples; FFT size = next power of 2 >= 960 → 1024.
        let fft_size = 1024usize;
        Self {
            cfg,
            noise_profile: vec![0.0f32; fft_size / 2 + 1],
            profile_frames: 0,
            calibration_frames: 10, // ~200 ms of silence for initial profile
        }
    }

    /// Process one frame in place. Returns `true` if audio passed the gate.
    pub fn process(&mut self, samples: &mut Vec<f32>) {
        let rms = rms(samples);

        // --- Noise gate ---------------------------------------------------
        if rms < self.cfg.noise_threshold {
            // Update noise profile from this silent frame.
            self.update_profile(samples);
            // Zero the frame — but still transmit it so the receiver's
            // playback clock never stalls (dropping frames causes choppy audio).
            samples.iter_mut().for_each(|s| *s = 0.0);

        }

        // --- Spectral subtraction ----------------------------------------
        if self.profile_frames >= self.calibration_frames {
            self.spectral_subtract(samples);
        }

    }

    fn update_profile(&mut self, samples: &[f32]) {
        let fft_size = (self.noise_profile.len() - 1) * 2;
        let spectrum = real_dft(samples, fft_size);

        // Exponential moving average of the power spectrum.
        let alpha = if self.profile_frames < self.calibration_frames {
            1.0 / (self.profile_frames + 1) as f32 // accumulate initially
        } else {
            0.05 // slow adaptation once calibrated
        };

        for (p, s) in self.noise_profile.iter_mut().zip(spectrum.iter()) {
            *p = *p * (1.0 - alpha) + s * alpha;
        }
        self.profile_frames = self.profile_frames.saturating_add(1);
    }

    fn spectral_subtract(&self, samples: &mut Vec<f32>) {
        let fft_size = (self.noise_profile.len() - 1) * 2;
        let n = samples.len();

        // Pad or truncate to fft_size for DFT.
        let mut padded = samples.clone();
        padded.resize(fft_size, 0.0);
        apply_hann_window(&mut padded);

        let spectrum = real_dft(&padded, fft_size);
        let mut spectrum_complex = real_dft_complex(&padded, fft_size);

        // Subtract noise floor, floored at a small residual to avoid musical noise.
        let reduction = self.cfg.noise_reduction;
        for (i, (mag2, (re, im))) in spectrum
            .iter()
            .zip(spectrum_complex.iter_mut())
            .enumerate()
        {
            let noise = self.noise_profile[i];
            let signal_mag2 = (mag2 - reduction * noise).max(noise * 0.01);
            if *mag2 > 1e-12 {
                let scale = (signal_mag2 / mag2).sqrt();
                *re *= scale;
                *im *= scale;
            }
        }

        // Inverse DFT back to time domain.
        let filtered = real_idft(&spectrum_complex, fft_size);

        // Copy back (only the original sample count, without Hann tail).
        for (dst, src) in samples.iter_mut().zip(filtered.iter().take(n)) {
            *dst = src.clamp(-1.0, 1.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Minimal DFT helpers (no external FFT crate dependency)
// For production, swap these with rustfft for O(N log N) performance.
// ---------------------------------------------------------------------------

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

fn apply_hann_window(samples: &mut [f32]) {
    let n = samples.len();
    for (i, s) in samples.iter_mut().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos());
        *s *= w;
    }
}

/// Returns power spectrum (|X[k]|²) for k = 0..=N/2.
fn real_dft(samples: &[f32], n: usize) -> Vec<f32> {
    let half = n / 2 + 1;
    let mut out = vec![0.0f32; half];
    for k in 0..half {
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, &x) in samples.iter().take(n).enumerate() {
            let angle = -2.0 * std::f32::consts::PI * k as f32 * i as f32 / n as f32;
            re += x * angle.cos();
            im += x * angle.sin();
        }
        out[k] = re * re + im * im;
    }
    out
}

/// Returns complex spectrum as (re, im) pairs for k = 0..=N/2.
fn real_dft_complex(samples: &[f32], n: usize) -> Vec<(f32, f32)> {
    let half = n / 2 + 1;
    let mut out = vec![(0.0f32, 0.0f32); half];
    for k in 0..half {
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, &x) in samples.iter().take(n).enumerate() {
            let angle = -2.0 * std::f32::consts::PI * k as f32 * i as f32 / n as f32;
            re += x * angle.cos();
            im += x * angle.sin();
        }
        out[k] = (re, im);
    }
    out
}

/// Reconstruct time-domain signal from one-sided complex spectrum.
fn real_idft(spectrum: &[(f32, f32)], n: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; n];
    for (i, o) in out.iter_mut().enumerate() {
        let mut val = 0.0f32;
        for (k, &(re, im)) in spectrum.iter().enumerate() {
            let angle = 2.0 * std::f32::consts::PI * k as f32 * i as f32 / n as f32;
            let scale = if k == 0 || k == n / 2 { 1.0 } else { 2.0 };
            val += scale * (re * angle.cos() - im * angle.sin());
        }
        *o = val / n as f32;
    }
    out
}
