use std::{process::Stdio, sync::Arc, time::Duration};

use anyhow::{Result, ensure};
use bytes::Bytes;
#[cfg(target_os = "linux")]
mod voice_decoder;
#[cfg(not(target_os = "linux"))]
use opus_decoder::OpusDecoder;
#[cfg(target_os = "linux")]
use voice_decoder::OpusDecoder;
use robotd::pb::{AudioHeader, AudioPacket, audio_packet::Payload};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_stream::wrappers::ReceiverStream;
use webrtc::{
    media::Sample,
    track::{
        track_local::track_local_static_sample::TrackLocalStaticSample, track_remote::TrackRemote,
    },
};

use crate::rpc::{ApiError, Robot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    Vp8,
    H264,
    Vp9,
}

impl VideoCodec {
    pub fn capability(self) -> webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability {
        use webrtc::api::media_engine::{MIME_TYPE_H264, MIME_TYPE_VP8, MIME_TYPE_VP9};
        let (mime, fmtp) = match self {
            Self::Vp8 => (MIME_TYPE_VP8, ""),
            Self::H264 => (MIME_TYPE_H264, "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"),
            Self::Vp9 => (MIME_TYPE_VP9, "profile-id=0"),
        };
        webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability {
            mime_type: mime.into(),
            clock_rate: 90_000,
            sdp_fmtp_line: fmtp.into(),
            ..Default::default()
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct CaptureSettings {
    pub size: String,
    pub fps: u32,
    pub mic: String,
    #[serde(default)]
    pub codec: VideoCodec,
    #[serde(default)]
    pub bitrate_kbps: u32,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self { size: "640x480".into(), fps: 15, mic: "configured".into(), codec: VideoCodec::Vp8, bitrate_kbps: 0 }
    }
}

impl CaptureSettings {
    fn path() -> std::path::PathBuf {
        std::env::var_os("STATE_DIRECTORY").map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/robot-remote"))
            .join("capture.json")
    }
    pub fn load() -> Result<Self> {
        match std::fs::read(Self::path()) {
            Ok(data) => Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn rate(&self, wired: bool) -> u32 {
        if self.bitrate_kbps == 0 && self.codec == VideoCodec::H264 && self.size == "1280x720" {
            // 维护口会把 15 帧升到 30 帧，不能再把同一份预算分给两倍的帧。
            return if wired { 3600 } else { 120 * self.fps.max(15) };
        }
        let base = match (self.bitrate_kbps, self.size.as_str()) {
            (0, "1920x1080") => 2400,
            (0, "1280x720") => 1200,
            (0, "800x600") => 720,
            (0, _) => 480,
            (rate, _) => rate,
        };
        if wired { base * 2 } else { base }
    }

    pub async fn save(&self, ffmpeg: &str) -> Result<()> {
        ensure!(matches!(self.size.as_str(), "640x480"|"800x600"|"1280x720"|"1920x1080") && matches!(self.fps, 10|15|20|30), "不支持的图传档位");
        ensure!(matches!(self.mic.as_str(), "configured"|"camera"|"external"|"mix"), "未知拾音设备");
        ensure!(matches!(self.bitrate_kbps, 0 | 480..=6000), "码率超出范围");
        ensure!(self.codec != VideoCodec::H264 || self.size != "1920x1080", "H.264 Level 3.1 最高支持 720p");
        // 不占用实车摄像头，确认当前 FFmpeg 能输出可分帧的数据后再更新配置。
        if self.codec != VideoCodec::Vp8 {
            self.probe(ffmpeg).await?;
        }
        let path = Self::path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(tmp,path)?;
        Ok(())
    }

    async fn probe(&self, ffmpeg: &str) -> Result<()> {
        let (frames, mut rx) = watch::channel(Default::default());
        let (status, _) = watch::channel("starting");
        let source = format!("color=s={}:r={}", self.size, self.fps);
        tokio::select! {
            result = capture(ffmpeg, "lavfi", &source, self, false, &frames, &status) => result,
            ready = rx.changed() => Ok(ready?),
            _ = tokio::time::sleep(Duration::from_secs(3)) => anyhow::bail!("车端编码器未及时出帧，请检查 FFmpeg"),
        }
    }
}

pub async fn camera(
    ffmpeg: &str,
    format: &str,
    source: &str,
    settings: CaptureSettings,
    wired: bool,
    frames: watch::Sender<Arc<Sample>>,
    status: watch::Sender<&'static str>,
) {
    loop {
        if let Err(error) = capture(ffmpeg, format, source, &settings, wired, &frames, &status).await
            && status.send_replace("offline") != "offline"
        {
            eprintln!("摄像头采集失败：{error}");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn capture(
    ffmpeg: &str,
    format: &str,
    source: &str,
    settings: &CaptureSettings,
    wired: bool,
    frames: &watch::Sender<Arc<Sample>>,
    status: &watch::Sender<&str>,
) -> Result<()> {
    let mut command = Command::new(ffmpeg);
    command.args(["-nostdin", "-loglevel", "error", "-f", format]);
    if format == "v4l2" {
        command.args(["-input_format", "mjpeg", "-framerate", "30", "-video_size", &settings.size,
            "-threads", "1", "-probesize", "32", "-analyzeduration", "1"]);
    } else {
        command.arg("-re");
    }
    // fps 滤镜会等下一帧再决定取舍。相机低照度下未必跑满 30 Hz，每个时间窗取首帧。
    let filter = if wired {
        "hflip,vflip".to_owned()
    } else if format == "v4l2" {
        format!("select='isnan(prev_selected_t)+gt(floor((t-start_t)*{0}+0.5),floor((prev_selected_t-start_t)*{0}+0.5))',hflip,vflip", settings.fps)
    } else {
        format!("fps={},scale={}", settings.fps, settings.size.replace('x', ":"))
    };
    // 限制关键帧突发，避免蜂窝上行排队；编码前先丢弃不需要的采集帧。
    let kbps = settings.rate(wired);
    let rate = format!("{kbps}k");
    // 给周期性 IDR 留出余量，避免 x264 在关键帧后骤降画质。
    let buffer = format!("{}k", if settings.codec == VideoCodec::H264 { kbps / 3 } else { kbps / 5 });
    // 维护口保留相机原始时间间隔，弱光降帧时不能按恒定 30 Hz 推进播放时钟。
    let time_base = if wired { "1:1000".to_string() } else { format!("1:{}", settings.fps) };
    command.args(["-i", source, "-an", "-vf", &filter, "-fps_mode", "passthrough",
        "-enc_time_base", &time_base, "-threads", "3", "-g", &settings.fps.to_string(),
        "-b:v", &rate, "-maxrate", &rate, "-bufsize", &buffer,
        "-flush_packets", "1", "-pix_fmt", "yuv420p"]);
    match settings.codec {
        VideoCodec::H264 => {
            // Annex B 不带帧长。读取同一编码包的长度，避免等下一个 AUD 才发出本帧。
            command.args(["-c:v", "libx264", "-preset", "veryfast", "-tune", "zerolatency",
                "-profile:v", "baseline", "-level:v", "3.1", "-bf", "0",
                "-x264-params", "repeat-headers=1:scenecut=0:ipratio=1.1",
                "-stats_mux_pre", "pipe:2", "-stats_mux_pre_fmt", "{pts}:{size}", "-f", "h264"])
                .stderr(Stdio::piped());
        }
        codec => {
            let encoder = if codec == VideoCodec::Vp9 { "libvpx-vp9" } else { "libvpx" };
            command.args(["-c:v", encoder, "-minrate", &rate, "-deadline", "realtime",
                "-cpu-used", "6", "-lag-in-frames", "0", "-f", "ivf"]);
            if codec == VideoCodec::Vp9 {
                command.args(["-row-mt", "1", "-tile-columns", "1"]);
            }
        }
    }
    let mut child = command.arg("pipe:1")
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.as_mut().unwrap();
    let mut sizes = child.stderr.as_mut().map(|pipe| BufReader::new(pipe).lines());
    if sizes.is_none() {
        let mut header = [0; 32];
        tokio::time::timeout(Duration::from_secs(8), stdout.read_exact(&mut header)).await??;
        let fourcc = if settings.codec == VideoCodec::Vp9 { b"VP90" } else { b"VP80" };
        ensure!(&header[..4] == b"DKIF" && &header[8..12] == fourcc, "FFmpeg 输出与协商编码不符");
    }
    let mut last_pts = None;
    loop {
        let frame = async {
            let (pts, size) = if let Some(lines) = &mut sizes {
                let line = lines.next_line().await?.ok_or_else(|| anyhow::anyhow!("H.264 编码器退出"))?;
                let (pts, size) = line.split_once(':').ok_or_else(|| anyhow::anyhow!("H.264 编码失败：{line}"))?;
                (pts.parse::<u64>()?, size.parse::<usize>()?)
            } else {
                let mut header = [0; 12];
                stdout.read_exact(&mut header).await?;
                (u64::from_le_bytes(header[4..].try_into().unwrap()),
                 u32::from_le_bytes(header[..4].try_into().unwrap()) as usize)
            };
            ensure!((1..=1_048_576).contains(&size), "视频帧长度无效");
            let mut payload = vec![0; size];
            stdout.read_exact(&mut payload).await?;
            let duration = match last_pts.replace(pts) {
                Some(prev) if wired && pts > prev => Duration::from_millis(pts - prev),
                _ => Duration::from_secs_f64(1.0 / settings.fps as f64),
            };
            Ok::<_, anyhow::Error>(Arc::new(Sample {
                data: Bytes::from(payload),
                duration,
                ..Default::default()
            }))
        };
        frames.send_replace(tokio::time::timeout(Duration::from_secs(5), frame).await??);
        status.send_replace("live");
    }
}

pub async fn send_video(track: Arc<TrackLocalStaticSample>, mut frames: watch::Receiver<Arc<Sample>>) {
    // 仅在对端协商了该扩展时发送。即时显示优先于等待后续帧平滑播放。
    let delays = [webrtc::rtp::extension::HeaderExtension::PlayoutDelay(Default::default())];
    // FFmpeg 周期性生成关键帧，丢帧后接收端可从下一关键帧恢复。
    while frames.changed().await.is_ok() {
        let sample = frames.borrow_and_update().clone();
        if track.write_sample_with_extensions(&sample, &delays).await.is_err() {
            return;
        }
    }
}

pub async fn mic(
    ffmpeg: &str,
    format: &str,
    source: &str,
    packets: mpsc::Sender<Bytes>,
    status: watch::Sender<&'static str>,
) {
    loop {
        if packets.is_closed() {
            return;
        }
        if let Err(error) = capture_mic(ffmpeg, format, source, &packets, &status).await
            && !packets.is_closed()
            && status.send_replace("offline") != "offline"
        {
            eprintln!("麦克风采集失败：{error}");
        }
        if packets.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn capture_mic(
    ffmpeg: &str,
    format: &str,
    source: &str,
    packets: &mpsc::Sender<Bytes>,
    status: &watch::Sender<&str>,
) -> Result<()> {
    let mut command = Command::new(ffmpeg);
    command.args(["-nostdin", "-loglevel", "error", "-f", format]);
    if format == "alsa" {
        command.args(["-ac", "1", "-ar", "48000"]);
    } else {
        command.arg("-re");
    }
    if format == "alsa" && source == "robot_mixed" {
        command.args(["-i", "robot_external", "-f", "alsa", "-ac", "1", "-ar", "48000", "-i", "robot_camera",
            "-filter_complex", "[0:a]aresample=async=1[a];[1:a]aresample=async=1[b];[a][b]amix=inputs=2:duration=shortest"]);
    } else {
        command.args(["-i", source]);
    }
    let mut child = command
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-c:a",
            "libopus",
            "-application",
            "voip",
            "-frame_duration",
            "20",
            "-b:a",
            "32k",
            // 20 ms 刷出 Ogg 页，避免默认 1 秒攒页引入上行延迟。
            "-page_duration",
            "20000",
            "-flush_packets",
            "1",
            "-f",
            "ogg",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    read_ogg_packets(
        &mut stdout,
        Duration::from_secs(8),
        Duration::from_secs(5),
        |pkt| {
            status.send_replace("live");
            match packets.try_send(pkt) {
                // 队列满时丢弃新包，避免背压堵死 FFmpeg 管道。
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(true),
                Err(mpsc::error::TrySendError::Closed(_)) => Ok(false),
            }
        },
    )
    .await
}

async fn read_ogg_packets<R: AsyncRead + Unpin>(
    reader: &mut R,
    first_timeout: Duration,
    next_timeout: Duration,
    mut on_packet: impl FnMut(Bytes) -> Result<bool>,
) -> Result<()> {
    let mut seen = 0_u8;
    let mut got_audio = false;
    let mut packet = Vec::new();
    loop {
        let timeout = if got_audio { next_timeout } else { first_timeout };
        let mut header = [0_u8; 27];
        tokio::time::timeout(timeout, reader.read_exact(&mut header)).await??;
        ensure!(&header[..4] == b"OggS", "FFmpeg 未输出 Ogg 流");
        let header_type = header[5];
        let segments = header[26] as usize;
        let mut lacing = vec![0_u8; segments];
        tokio::time::timeout(next_timeout, reader.read_exact(&mut lacing)).await??;
        let payload_len: usize = lacing.iter().map(|&n| n as usize).sum();
        let mut payload = vec![0_u8; payload_len];
        tokio::time::timeout(next_timeout, reader.read_exact(&mut payload)).await??;

        if header_type & 0x01 == 0 {
            packet.clear();
        }
        let mut offset = 0;
        for seg_len in lacing {
            let len = seg_len as usize;
            ensure!(packet.len() + len <= 65_536, "Ogg Opus 包长度超限");
            packet.extend_from_slice(&payload[offset..offset + len]);
            offset += len;
            if seg_len < 255 {
                let complete = std::mem::take(&mut packet);
                if seen == 0 {
                    ensure!(complete.starts_with(b"OpusHead"), "Ogg 流缺少 OpusHead");
                    seen = 1;
                } else if seen == 1 {
                    ensure!(complete.starts_with(b"OpusTags"), "Ogg 流缺少 OpusTags");
                    seen = 2;
                } else if !complete.is_empty() {
                    got_audio = true;
                    if !on_packet(Bytes::from(complete))? {
                        return Ok(());
                    }
                }
            }
        }
    }
}

pub async fn send_audio(
    track: Arc<TrackLocalStaticSample>,
    mut packets: mpsc::Receiver<Bytes>,
) {
    while let Some(data) = packets.recv().await {
        let sample = Sample {
            data,
            duration: Duration::from_millis(20),
            ..Default::default()
        };
        if track.write_sample(&sample).await.is_err() {
            return;
        }
    }
}

type Pcm = mpsc::Sender<AudioPacket>;

pub struct Talk {
    pub pcm: watch::Sender<Option<Pcm>>,
    pub status: watch::Sender<Value>,
    pub track_ready: Arc<std::sync::atomic::AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl Default for Talk {
    fn default() -> Self {
        let (pcm, _) = watch::channel(None);
        let (status, _) = watch::channel(json!({"phase":"idle"}));
        Self {
            pcm,
            status,
            track_ready: Default::default(),
            task: None,
        }
    }
}

impl Talk {
    pub async fn begin(&mut self, robot: &Robot) -> Result<Value, ApiError> {
        if !self.track_ready.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ApiError::new("AUDIO_OFFLINE", "会话没有 Opus 麦克风音轨"));
        }
        if self.task.as_ref().is_some_and(|task| !task.is_finished()) {
            return Err(ApiError::new("AUDIO_BUSY", "上一段喊话仍在播放"));
        }
        let status = robot.call("get_audio_state", json!({})).await?;
        if status["phase"] == "disabled" {
            return Err(ApiError::new("AUDIO_OFFLINE", "robotd 尚未启用音频"));
        }
        // 放大缓冲队列以容忍弱网下 RTP 包突刺到达。
        let (queue, rx) = mpsc::channel(32);
        queue
            .try_send(AudioPacket {
                payload: Some(Payload::Header(AudioHeader {
                    sample_rate_hz: 48_000,
                    channels: 1,
                })),
            })
            .unwrap();
        let status = json!({"phase":"accepted"});
        self.status.send_replace(status.clone());
        self.pcm.send_replace(Some(queue));
        let robot = robot.clone();
        let phase = self.status.clone();
        let pcm = self.pcm.clone();
        self.task = Some(tokio::spawn(async move {
            let mut client = robot.client.clone();
            let req = robot.request(ReceiverStream::new(rx));
            let status = match client.play_audio(req).await {
                Ok(response) => json!({"phase":response.into_inner().phase}),
                Err(e) => {
                    let mut error = ApiError::from(e);
                    if error.code == "RESOURCE_EXHAUSTED" {
                        error.code = "AUDIO_BUSY".into();
                    }
                    json!({"phase":"failed","code":error.code,"message":error.message})
                }
            };
            pcm.send_replace(None);
            phase.send_replace(status);
        }));
        Ok(status)
    }

    pub fn end(&self) -> Value {
        self.pcm.send_replace(None);
        json!({"phase":self.status.borrow()["phase"]})
    }

    pub async fn abort(&mut self) {
        self.pcm.send_replace(None);
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.status.send_replace(json!({"phase":"idle"}));
    }
}

pub async fn microphone(track: Arc<TrackRemote>, pcm: watch::Sender<Option<Pcm>>) {
    let mut decoder = match OpusDecoder::new(48_000, 1) {
        Ok(decoder) => decoder,
        Err(error) => {
            eprintln!("喊话解码器初始化失败：{error}");
            return;
        }
    };
    let mut decoded = [0_i16; 5760];
    // 不对无包设超时，避免静音停顿或 DTX 期间误中断喊话；直到音轨关闭才清理。
    while let Ok((packet, _)) = track.read_rtp().await {
        let queue = pcm.borrow().clone();
        if let Some(queue) = queue
            && let Ok(count) = decoder.decode(&packet.payload, &mut decoded, false)
        {
            let data = decoded[..count]
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect();
            let _ = queue.try_send(AudioPacket {
                payload: Some(Payload::Pcm(data)),
            });
        }
    }
    pcm.send_replace(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn previous_capture_settings_keep_their_bitrate() {
        let mut s: CaptureSettings = serde_json::from_str(
            r#"{"size":"1280x720","fps":15,"mic":"configured"}"#).unwrap();
        assert_eq!(s.codec, VideoCodec::Vp8);
        assert_eq!((s.rate(false), s.rate(true)), (1200, 2400));
        s.codec = VideoCodec::H264;
        assert_eq!((s.rate(false), s.rate(true)), (1800, 3600));
        s.fps = 30;
        assert_eq!(s.rate(false), 3600);
        s.bitrate_kbps = 1800;
        assert_eq!((s.rate(false), s.rate(true)), (1800, 3600));
    }

    #[tokio::test]
    #[ignore = "需要带 libvpx、libx264 和 stats_mux_pre 的 FFmpeg"]
    async fn camera_codecs_packetize() -> Result<()> {
        for codec in [VideoCodec::Vp8, VideoCodec::H264, VideoCodec::Vp9] {
            let mut s = CaptureSettings {
                codec, size: "1280x720".into(), bitrate_kbps: 1800, ..Default::default()
            };
            s.probe("ffmpeg").await?;
            for wired in [false, true] {
                s.fps = if wired { 30 } else { 15 };
                let (frames, mut rx) = watch::channel(Default::default());
                let (status, _) = watch::channel("starting");
                let mut payloader = codec.capability().payloader_for_codec()?;
                let source = format!("testsrc2=size=1280x720:rate={}", s.fps);
                tokio::select! {
                    res = capture("ffmpeg", "lavfi", &source, &s, wired, &frames, &status) => res?,
                    res = async {
                        for _ in 0..8 {
                            rx.changed().await?;
                            let frame = rx.borrow_and_update().clone();
                            assert!((0.03..0.07).contains(&frame.duration.as_secs_f64()), "{codec:?} {:?}", frame.duration);
                            if codec == VideoCodec::H264 {
                                assert!(frame.data.starts_with(&[0,0,0,1]));
                            }
                            assert!(!payloader.payload(1180, &frame.data)?.is_empty());
                        }
                        Ok::<_, anyhow::Error>(())
                    } => res?,
                }
            }
        }
        Ok(())
    }

    fn ogg_page(header_type: u8, lacing: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut page = Vec::with_capacity(27 + lacing.len() + payload.len());
        page.extend_from_slice(b"OggS");
        page.push(0);
        page.push(header_type);
        page.extend_from_slice(&[0; 20]);
        page.push(lacing.len() as u8);
        page.extend_from_slice(lacing);
        page.extend_from_slice(payload);
        page
    }

    #[tokio::test]
    async fn ogg_reader_skips_headers_and_splits_multi_and_spanning_packets() {
        let mut stream = Vec::new();
        stream.extend(ogg_page(0x02, &[19], b"OpusHead\x01\x01\x38\x01\x80\xbb\x00\x00\x00\x00\x00"));
        stream.extend(ogg_page(0x00, &[16], b"OpusTags\x00\x00\x00\x00\x00\x00\x00\x00"));
        // 同页包含两个独立包。
        stream.extend(ogg_page(0x00, &[3, 4], b"aaabbbb"));
        // 恰好 255 字节包以 0 长度段收尾，以及跨页长包（255 + 20 = 275 字节）。
        let exact_255 = vec![0x5a_u8; 255];
        let mut spanning_part1 = vec![0x7c_u8; 255];
        let spanning_part2 = vec![0x7c_u8; 20];
        let mut page3_payload = exact_255.clone();
        page3_payload.append(&mut spanning_part1);
        stream.extend(ogg_page(0x00, &[255, 0, 255], &page3_payload));
        stream.extend(ogg_page(0x01, &[20], &spanning_part2));

        let mut packets = Vec::new();
        let mut cursor = Cursor::new(stream);
        let result = read_ogg_packets(
            &mut cursor,
            Duration::from_secs(1),
            Duration::from_secs(1),
            |pkt| {
                packets.push(pkt.to_vec());
                Ok(packets.len() < 4)
            },
        )
        .await;
        assert!(result.is_ok());
        assert_eq!(packets.len(), 4);
        assert_eq!(packets[0], b"aaa");
        assert_eq!(packets[1], b"bbbb");
        assert_eq!(packets[2], exact_255);
        assert_eq!(packets[3], vec![0x7c_u8; 275]);
    }

    #[tokio::test]
    async fn ogg_reader_rejects_non_ogg_or_missing_opus_head() {
        let mut bad_magic = Cursor::new(b"NOT_OGG_STREAM_DATA_LONG_ENOUGH".to_vec());
        assert!(
            read_ogg_packets(&mut bad_magic, Duration::from_secs(1), Duration::from_secs(1), |_| {
                Ok(true)
            })
            .await
            .is_err()
        );

        let bad_head = ogg_page(0x02, &[8], b"VorbisHd");
        let mut bad_cursor = Cursor::new(bad_head);
        assert!(
            read_ogg_packets(&mut bad_cursor, Duration::from_secs(1), Duration::from_secs(1), |_| {
                Ok(true)
            })
            .await
            .is_err()
        );
    }
}
