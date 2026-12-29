use anyhow::{Context, Result, ensure};
use robot_wan::rpc::Robot;
use robotd::pb::{AudioHeader, AudioPacket, audio_packet::Payload};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

#[tokio::main]
async fn main() -> Result<()> {
    let rate = std::env::args().nth(1).context("缺少采样率")?.parse()?;
    let robot = Robot::new("127.0.0.1:50051", std::env::var("ROBOTD_API_TOKEN").ok())?;
    let (tx, rx) = mpsc::channel(4);
    let input = async move {
        tx.send(AudioPacket {
            payload: Some(Payload::Header(AudioHeader {
                sample_rate_hz: rate,
                channels: 1,
            })),
        })
        .await?;
        let mut stdin = tokio::io::stdin();
        let mut buf = [0u8; 4096];
        loop {
            let n = stdin.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            let mut data = buf[..n].to_vec();
            if n % 2 == 1 {
                data.push(stdin.read_u8().await?);
            }
            tx.send(AudioPacket {
                payload: Some(Payload::Pcm(data)),
            })
            .await?;
        }
        Ok::<(), anyhow::Error>(())
    };
    let req = robot.request(ReceiverStream::new(rx));
    let mut client = robot.client;
    let play = async { Ok::<_, anyhow::Error>(client.play_audio(req).await?.into_inner()) };
    let (_, result) = tokio::try_join!(input, play)?;
    ensure!(result.phase == "completed", "播放状态 {}", result.phase);
    Ok(())
}
