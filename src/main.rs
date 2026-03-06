mod audio;
mod noise_filter;
mod network;
mod protocol;

use anyhow::Result;
use clap::{Parser, Subcommand};
use tracing::info;

#[derive(Parser)]
#[command(name = "voice-talk", about = "Local network voice chat with noise filtering")]
struct Cli {
    #[command(subcommand)]
    mode: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Host a voice session (listens for incoming connections)
    Host {
        #[arg(short, long, default_value = "0.0.0.0")]
        bind: String,
        #[arg(short, long, default_value = "9876")]
        port: u16,
        /// Noise gate threshold (0.0 - 1.0)
        #[arg(long, default_value = "0.02")]
        noise_threshold: f32,
        /// Spectral noise reduction strength (0.0 - 1.0)
        #[arg(long, default_value = "0.0")]
        noise_reduction: f32,
    },
    /// Connect to a voice session host
    Join {
        host: String,
        #[arg(short, long, default_value = "9876")]
        port: u16,
        /// Noise gate threshold (0.0 - 1.0)
        #[arg(long, default_value = "0.02")]
        noise_threshold: f32,
        /// Spectral noise reduction strength (0.0 - 1.0)
        #[arg(long, default_value = "0.0")]
        noise_reduction: f32,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_target(false)
        .with_level(true)
        .init();

    let cli = Cli::parse();

    match cli.mode {
        Mode::Host { bind, port, noise_threshold, noise_reduction } => {
            info!("Starting host on {}:{}", bind, port);
            let filter_cfg = noise_filter::FilterConfig { noise_threshold, noise_reduction };
            network::run_host(&bind, port, filter_cfg).await?;
        }
        Mode::Join { host, port, noise_threshold, noise_reduction } => {
            info!("Joining {}:{}", host, port);
            let filter_cfg = noise_filter::FilterConfig { noise_threshold, noise_reduction };
            network::run_client(&host, port, filter_cfg).await?;
        }
    }

    Ok(())
}
