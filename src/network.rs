use crate::{
    audio,
    noise_filter::{FilterConfig, NoiseFilter},
    protocol::{Packet, FRAME_SAMPLES},
};
use anyhow::Result;
use ringbuf::traits::{Consumer as _, Producer as _};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tracing::{info, warn};

pub async fn run_host(bind: &str, port: u16, filter_cfg: FilterConfig) -> Result<()> {
    let addr = format!("{}:{}", bind, port);
    let listener = TcpListener::bind(&addr).await?;
    info!("Listening on {} — waiting for peer…", addr);
    let (stream, peer) = listener.accept().await?;
    info!("Peer connected from {}", peer);
    run_session(stream, filter_cfg).await
}

pub async fn run_client(host: &str, port: u16, filter_cfg: FilterConfig) -> Result<()> {
    let addr = format!("{}:{}", host, port);
    info!("Connecting to {}…", addr);
    let stream = TcpStream::connect(&addr).await?;
    info!("Connected");
    run_session(stream, filter_cfg).await
}

async fn run_session(stream: TcpStream, filter_cfg: FilterConfig) -> Result<()> {
    stream.set_nodelay(true)?;
    let (reader, mut writer) = stream.into_split();

    let mut capture = audio::start_capture()?;
    let mut playback = audio::start_playback()?;

    info!(
        "Session live — noise_gate={:.3}  spectral_reduction={:.2}",
        filter_cfg.noise_threshold, filter_cfg.noise_reduction
    );
    info!("Press Ctrl+C to quit.");

    // Channel depth = 1: if the TCP writer is busy, we drop the oldest frame.
    // This keeps end-to-end latency bounded — we never queue up stale audio.
    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::channel::<Vec<f32>>(1);
    let seq = Arc::new(AtomicU16::new(0));

    // -----------------------------------------------------------------------
    // Capture thread — dedicated OS thread, no async overhead, no sleep
    // -----------------------------------------------------------------------
    let _capture_thread = std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let mut filter = NoiseFilter::new(filter_cfg);
            let mut buf = Vec::with_capacity(FRAME_SAMPLES);

            loop {
                // Spin-drain until we have exactly one full frame.
                // std::hint::spin_loop() yields the CPU hyper-thread without
                // parking the OS thread (no scheduler wake-up latency).
                while buf.len() < FRAME_SAMPLES {
                    if let Some(s) = capture.consumer.try_pop() {
                        buf.push(s);
                    } else {
                        std::hint::spin_loop();
                    }
                }

                // Noise filter (in-place, zeros silent frames, never drops).
                filter.process(&mut buf);

                // try_send: drop this frame if channel is full.
                // This is intentional — stale audio is worse than a gap.
                let _ = frame_tx.try_send(std::mem::replace(
                    &mut buf,
                    Vec::with_capacity(FRAME_SAMPLES),
                ));
            }
        })?;

    // -----------------------------------------------------------------------
    // Async TCP writer — writes frames as soon as they arrive
    // -----------------------------------------------------------------------
    let seq_send = Arc::clone(&seq);
    let send_task = tokio::spawn(async move {
        while let Some(samples) = frame_rx.recv().await {
            let s = seq_send.fetch_add(1, Ordering::Relaxed);
            let pkt = Packet::new(s, samples);
            let encoded = pkt.encode();
            if let Err(e) = writer.write_all(&encoded).await {
                warn!("Send error: {}", e);
                break;
            }
        }
    });

    // -----------------------------------------------------------------------
    // Async TCP reader → playback ring buffer (zero-copy path)
    // -----------------------------------------------------------------------
    let recv_task = tokio::spawn(async move {
        let mut rd = reader;
        let mut last_seq: Option<u16> = None;

        loop {
            match Packet::read_from(&mut rd).await {
                Ok(pkt) => {
                    // Log gaps but keep playing — don't stall on loss.
                    if let Some(prev) = last_seq {
                        let gap = pkt.seq.wrapping_sub(prev.wrapping_add(1));
                        if gap != 0 {
                            warn!("Packet gap: {} frame(s) lost", gap);
                        }
                    }
                    last_seq = Some(pkt.seq);

                    // Push directly into the lock-free playback ring.
                    for s in &pkt.samples {
                        let _ = playback.producer.try_push(*s);
                    }
                }
                Err(e) => {
                    warn!("Recv closed: {}", e);
                    break;
                }
            }
        }
    });

    tokio::select! {
        _ = recv_task  => info!("Remote peer disconnected"),
        _ = send_task  => info!("Send task ended"),
        _ = tokio::signal::ctrl_c() => info!("Interrupted"),
    }

    Ok(())
}
