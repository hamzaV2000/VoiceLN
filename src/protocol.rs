/// Wire protocol — framed PCM packets over TCP
///
/// ┌──────────────────────────────────────────┐
/// │  Magic (2B) │ Seq (2B) │ Len (2B)        │
/// │  0xB01C     │ u16 BE   │ payload bytes   │
/// └──────────────────────────────────────────┘
///
/// Payload: raw f32 LE PCM, mono, 48 kHz.
/// Frame size: 480 samples = 10 ms  (half of the original 20 ms)
/// Halving the frame size cuts the algorithmic latency from ~20ms to ~10ms.

use anyhow::{bail, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const MAGIC: u16 = 0xB01C;
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 1;
pub const FRAME_SAMPLES: usize = 480; // 10 ms @ 48 kHz  ← was 960 (20 ms)

pub struct Packet {
    pub seq: u16,
    pub samples: Vec<f32>,
}

impl Packet {
    pub fn new(seq: u16, samples: Vec<f32>) -> Self {
        Self { seq, samples }
    }

    pub fn encode(&self) -> Vec<u8> {
        let payload: Vec<u8> = self.samples.iter().flat_map(|&s| s.to_le_bytes()).collect();
        let len = payload.len() as u16;
        let mut buf = Vec::with_capacity(6 + payload.len());
        buf.extend_from_slice(&MAGIC.to_be_bytes());
        buf.extend_from_slice(&self.seq.to_be_bytes());
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(&payload);
        buf
    }

    pub async fn read_from<R: AsyncReadExt + Unpin>(reader: &mut R) -> Result<Self> {
        let mut header = [0u8; 6];
        reader.read_exact(&mut header).await?;

        let magic = u16::from_be_bytes([header[0], header[1]]);
        if magic != MAGIC {
            bail!("Bad magic: 0x{:04X}", magic);
        }
        let seq = u16::from_be_bytes([header[2], header[3]]);
        let len = u16::from_be_bytes([header[4], header[5]]) as usize;

        if len == 0 || len % 4 != 0 || len > 65_532 {
            bail!("Invalid payload length: {}", len);
        }

        let mut payload = vec![0u8; len];
        reader.read_exact(&mut payload).await?;

        let samples = payload
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();

        Ok(Self { seq, samples })
    }

    pub async fn write_to<W: AsyncWriteExt + Unpin>(&self, writer: &mut W) -> Result<()> {
        writer.write_all(&self.encode()).await?;
        Ok(())
    }
}
