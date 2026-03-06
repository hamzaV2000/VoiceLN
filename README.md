# voice-talk

Peer-to-peer local network voice chat in Rust with a two-stage noise filter.

## Build

```bash
cargo build --release
```

> Requires system libraries for audio on Linux: `sudo apt install libasound2-dev pkg-config`

## Usage

**Host side** (listens for one peer):
```bash
./target/release/voice-talk host
# or with custom options:
./target/release/voice-talk host --port 9876 --noise-threshold 0.02 --noise-reduction 0.7
```

**Client side** (connects to host):
```bash
./target/release/voice-talk join 192.168.1.42
# with options:
./target/release/voice-talk join 192.168.1.42 --port 9876 --noise-threshold 0.015 --noise-reduction 0.6
```

Press **Ctrl+C** to hang up on either side.

---

## Architecture

```
┌─────────────────────────────────────────────────────┐
│                    Each Peer                         │
│                                                      │
│  Microphone                                          │
│      │                                               │
│      ▼                                               │
│  cpal capture stream  ──►  ring buffer (f32 PCM)     │
│                                 │                    │
│                          [send task]                 │
│                                 │                    │
│                    ┌────────────▼──────────────┐     │
│                    │       NoiseFilter          │     │
│                    │  1. Noise Gate (RMS < thr) │     │
│                    │  2. Spectral Subtraction   │     │
│                    └────────────┬──────────────┘     │
│                                 │ f32 PCM frame       │
│                    ┌────────────▼──────────────┐     │
│                    │   Protocol framing         │     │
│                    │  [magic|seq|len|payload]   │     │
│                    └────────────┬──────────────┘     │
│                                 │ TCP bytes           │
│                         ◄───────┴──────►             │
│                                 │ TCP bytes           │
│                    ┌────────────▼──────────────┐     │
│                    │   Protocol decode          │     │
│                    └────────────┬──────────────┘     │
│                                 │ f32 PCM frame       │
│                      ring buffer (playback)          │
│                                 │                    │
│                          cpal output stream          │
│                                 │                    │
│                             Speaker                  │
└─────────────────────────────────────────────────────┘
```

### Wire format

Every 20 ms of audio (960 f32 samples @ 48 kHz mono) is framed as:

| Field  | Size  | Description                  |
|--------|-------|------------------------------|
| Magic  | 2 B   | `0xB01C`                    |
| Seq    | 2 B   | monotonic sequence (u16 BE)  |
| Len    | 2 B   | payload length in bytes      |
| Payload| N B   | f32 LE PCM samples           |

---

## Noise Filter

### Stage 1 — Noise Gate
Frames whose RMS power falls below `--noise-threshold` are **not transmitted**.
This is the fastest and cheapest filter and eliminates most ambient hiss when
you stop speaking.

| Threshold | Effect                                  |
|-----------|-----------------------------------------|
| 0.005     | Very sensitive — passes near-silence    |
| 0.02      | Default — good for quiet rooms          |
| 0.05      | Aggressive — only loud speech passes    |

### Stage 2 — Spectral Subtraction
For frames that pass the gate, the filter:
1. Accumulates a noise power spectrum from silent frames (first ~200 ms).
2. Subtracts `noise_reduction × noise_floor` from each DFT bin.
3. Reconstructs the signal via inverse DFT.

The floor is set to 1% of noise power per bin to avoid the "musical noise"
artefact from over-subtraction.

> **Note**: The DFT is a naive O(N²) implementation.  For production use,
> replace `real_dft` / `real_idft` with [`rustfft`](https://crates.io/crates/rustfft).

---

## Extending

- **Multiple peers**: replace `TcpListener::accept` with a loop and broadcast
  decoded audio to all other senders (simple mixer).
- **Compression**: add `opus` crate encoding before framing.
- **Encryption**: wrap the `TcpStream` with `tokio-rustls`.
- **TURN/relay**: replace raw TCP with a WebRTC data channel for NAT traversal.
