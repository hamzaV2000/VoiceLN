use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SampleRate, StreamConfig};
use ringbuf::{
    traits::{Consumer as _, Producer as _, Split},
    HeapCons, HeapProd, HeapRb,
};

pub const SAMPLE_RATE: u32 = crate::protocol::SAMPLE_RATE;
pub const FRAME_SAMPLES: usize = crate::protocol::FRAME_SAMPLES;

// Capture ring: 4 frames (~80ms) — enough for one cpal burst, not more.
const CAPTURE_RING: usize = FRAME_SAMPLES * 4;

// Playback jitter buffer: 3 frames (~60ms) — minimal, prevents underrun on LAN.
// We intentionally keep this tight; silence-fill handles the rare underrun.
const PLAYBACK_RING: usize = FRAME_SAMPLES * 3;

pub struct CaptureHandle {
    _stream: cpal::Stream,
    pub consumer: HeapCons<f32>,
}

pub struct PlaybackHandle {
    _stream: cpal::Stream,
    pub producer: HeapProd<f32>,
}

pub fn start_capture() -> Result<CaptureHandle> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .context("No default input device")?;
    tracing::info!("Capture device : {}", device.name()?);

    let config = choose_config(&device, true)?;
    let hw_channels = config.channels as usize;
    tracing::info!("Capture config  : {} Hz  {} ch", config.sample_rate.0, hw_channels);

    let rb = HeapRb::<f32>::new(CAPTURE_RING);
    let (mut prod, cons) = rb.split();

    let stream = device.build_input_stream(
        &config,
        move |data: &[f32], _| {
            let frames = data.len() / hw_channels;
            for f in 0..frames {
                let mut sum = 0.0f32;
                for ch in 0..hw_channels {
                    sum += data[f * hw_channels + ch];
                }
                // Non-blocking; drop on overflow rather than block the audio thread.
                let _ = prod.try_push(sum / hw_channels as f32);
            }
        },
        |err| tracing::error!("Capture error: {err}"),
        None,
    )?;
    stream.play()?;

    Ok(CaptureHandle { _stream: stream, consumer: cons })
}

pub fn start_playback() -> Result<PlaybackHandle> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .context("No default output device")?;
    tracing::info!("Playback device : {}", device.name()?);

    let config = choose_config(&device, false)?;
    let hw_channels = config.channels as usize;
    tracing::info!("Playback config : {} Hz  {} ch", config.sample_rate.0, hw_channels);

    let rb = HeapRb::<f32>::new(PLAYBACK_RING);
    let (prod, mut cons) = rb.split();

    let stream = device.build_output_stream(
        &config,
        move |data: &mut [f32], _| {
            let frames = data.len() / hw_channels;
            for f in 0..frames {
                // Silence-fill on underrun — no stutter, just a brief gap.
                let sample = cons.try_pop().unwrap_or(0.0);
                for ch in 0..hw_channels {
                    data[f * hw_channels + ch] = sample;
                }
            }
        },
        |err| tracing::error!("Playback error: {err}"),
        None,
    )?;
    stream.play()?;

    Ok(PlaybackHandle { _stream: stream, producer: prod })
}

fn choose_config(device: &cpal::Device, is_input: bool) -> Result<StreamConfig> {
    let supported: Vec<_> = if is_input {
        device.supported_input_configs()?.collect()
    } else {
        device.supported_output_configs()?.collect()
    };

    let pick = supported
        .iter()
        .find(|c| {
            c.sample_format() == SampleFormat::F32
                && c.min_sample_rate().0 <= SAMPLE_RATE
                && c.max_sample_rate().0 >= SAMPLE_RATE
        })
        .or_else(|| supported.iter().find(|c| c.sample_format() == SampleFormat::F32))
        .or_else(|| supported.first())
        .context("No supported audio config")?;

    let rate = if pick.min_sample_rate().0 <= SAMPLE_RATE && pick.max_sample_rate().0 >= SAMPLE_RATE {
        SampleRate(SAMPLE_RATE)
    } else {
        pick.max_sample_rate()
    };

    Ok(pick.clone().with_sample_rate(rate).into())
}
