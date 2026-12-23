//! 三路 PCM 独立缓冲，由同一个线程混合后提交声卡。
use crate::{config::Audio, pb};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;
use tonic::Status;

pub(crate) fn sound_dir() -> std::path::PathBuf {
    std::env::var_os("ROBOTD_SOUNDS_DIR")
        .map(Into::into)
        .unwrap_or_else(|| "/var/lib/robot-remote/sounds".into())
}

pub fn sound_names() -> Result<Vec<String>, Status> {
    let entries = match std::fs::read_dir(sound_dir()) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(Status::unavailable(e.to_string())),
    };
    let mut names = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| Status::unavailable(e.to_string()))?
            .path();
        if path.extension().is_some_and(|x| x == "wav")
            && path.is_file() && !path.is_symlink()
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

#[derive(Clone)]
pub struct Player(Arc<Mutex<Manager>>);
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Preset,
    Action,
    Voice,
}

struct Manager {
    volume: Arc<std::sync::atomic::AtomicU32>,
    cfg: Audio,
    tracks: [Option<Arc<Session>>; 3],
    worker_running: bool,
    simulated: bool,
}
struct State {
    paused: bool,
    offset_ms: u32,
    queue: VecDeque<u8>,
    eof: bool,
    cancelled: bool,
    done: bool,
    received: u64,
    fraction: u32,
    priming: bool,
    ends_at: Option<Instant>,
    status: pb::AudioStatus,
}
pub struct Session {
    state: Mutex<State>,

    changed: Notify,
    cfg: Audio,
    rate: u32,
    channels: u32,
    created: Instant,
    first_pcm: Mutex<Option<Instant>>,
}

impl Player {
    pub fn play_sound(
        &self,
        source: Source,
        name: &str,
        rt: &tokio::runtime::Handle,
    ) -> anyhow::Result<Arc<Session>> {
        self.play_wav(source, &sound_dir().join(format!("{name}.wav")), rt, 0, false)
    }

    fn play_wav(
        &self,
        source: Source,
        path: &std::path::Path,
        rt: &tokio::runtime::Handle,
        offset_ms: u32,
        paused: bool,
    ) -> anyhow::Result<Arc<Session>> {
        anyhow::ensure!(!path.is_symlink(), "不支持符号链接");
        let mut reader = hound::WavReader::open(path)?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.sample_format == hound::SampleFormat::Int && spec.bits_per_sample == 16,
            "预制语音需要 PCM16 WAV"
        );
        let duration_ms = (reader.duration() as u64 * 1000 / spec.sample_rate as u64) as u32;
        anyhow::ensure!(duration_ms > 0 && offset_ms <= duration_ms, "进度超出音频范围");
        if offset_ms > 0 {
            reader.seek((offset_ms as u64 * spec.sample_rate as u64 / 1000) as u32)?;
        }
        let session = self.start_track(
            source,
            pb::AudioHeader {
                channels: spec.channels.into(),
                sample_rate_hz: spec.sample_rate,
            },
        )?;
        {
            let mut s = session.state.lock().unwrap();
            s.paused = paused;
            s.offset_ms = offset_ms;
            s.status.preset = Some(pb::PresetPlayback {
                name: path.file_stem().unwrap().to_string_lossy().into_owned(),
                stream_id: s.status.stream_id.clone(),
                duration_ms,
                ..Default::default()
            });
        }
        let output = session.clone();
        let handle = rt.clone();
        rt.spawn_blocking(move || {
            let mut send = || -> anyhow::Result<()> {
                let mut block = Vec::with_capacity(4096);
                for sample in reader.samples::<i16>() {
                    block.extend_from_slice(&sample?.to_le_bytes());
                    if block.len() == 4096 {
                        handle.block_on(output.push(&block))?;
                        block.clear();
                    }
                }
                handle.block_on(output.push(&block))?;
                handle.block_on(output.finish())?;
                Ok(())
            };
            if let Err(e) = send() {
                let mut state = output.state.lock().unwrap();
                if !state.cancelled && !state.done {
                    eprintln!("预制语音读取失败：{e}");
                    state.status.error = e.to_string();
                    state.eof = true;
                }
            }
        });
        Ok(session)
    }
    pub fn new(cfg: Audio, simulated: bool) -> Self {
        Self(Arc::new(Mutex::new(Manager {
            volume: Arc::new(std::sync::atomic::AtomicU32::new(100)),
            cfg,
            tracks: Default::default(),
            worker_running: false,
            simulated,
        })))
    }
    pub fn configure(&self, cfg: Audio) {
        let mut m = self.0.lock().unwrap();
        for s in m.tracks.iter().flatten() {
            s.cancel();
        }
        m.cfg = cfg;
    }
    pub fn status(&self) -> pb::AudioStatus {
        let m = self.0.lock().unwrap();
        let mut status = m
            .tracks
            .iter()
            .flatten()
            .max_by_key(|s| (!s.state.lock().unwrap().done, s.created))
            .map(|s| s.status())
            .unwrap_or_else(|| pb::AudioStatus {
                phase: if m.cfg.enabled { "idle" } else { "disabled" }.into(),
                simulated: m.simulated,
                ..Default::default()
            });
        status.preset = m.tracks[Source::Preset as usize].as_ref().and_then(|track| {
            let s = track.state.lock().unwrap();
            let mut p = s.status.preset.clone()?;
            p.phase = if s.paused && !s.done { "paused".into() } else { s.status.phase.clone() };
            p.error = s.status.error.clone();
            p.position_ms = match p.phase.as_str() {
                "completed" => p.duration_ms,
                "cancelled" => 0,
                _ => (s.offset_ms + (s.status.submitted_frames * 1000 / track.rate as u64) as u32).min(p.duration_ms),
            };
            Some(p)
        });
        status.volume = Some(m.volume.load(std::sync::atomic::Ordering::Relaxed));
        status
    }
    pub fn transport(&self, r: &pb::SpeakerRequest, rt: &tokio::runtime::Handle) -> Result<(), Status> {
        let session = self.0.lock().unwrap().tracks[Source::Preset as usize].clone()
            .ok_or_else(|| Status::failed_precondition("没有预制音频正在播放"))?;
        let mut s = session.state.lock().unwrap();
        if r.expected_stream != s.status.stream_id || s.done {
            return Err(Status::failed_precondition("曲目已切换或结束"));
        }
        if r.stop {
            drop(s);
            session.cancel();
        } else if let Some(ms) = r.seek_ms {
            let name = &s.status.preset.as_ref().unwrap().name;
            let path = sound_dir().join(format!("{name}.wav"));
            let paused = r.paused.unwrap_or(s.paused);
            drop(s);
            self.play_wav(Source::Preset, &path, rt, ms, paused)
                .map_err(|e| Status::failed_precondition(e.to_string()))?;
        } else if let Some(paused) = r.paused {
            s.paused = paused;
        }
        Ok(())
    }
    pub fn set_volume(&self, volume: u32) -> Result<(), Status> {
        if volume > 100 {
            return Err(Status::invalid_argument("音量范围是 0～100"));
        }
        self.0
            .lock()
            .unwrap()
            .volume
            .store(volume, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    pub fn stop(&self) -> pb::AudioStatus {
        let m = self.0.lock().unwrap();
        for s in m.tracks.iter().flatten() {
            s.cancel();
        }
        drop(m);
        self.status()
    }
    pub fn start(&self, h: pb::AudioHeader) -> Result<Arc<Session>, Status> {
        self.start_track(Source::Voice, h)
    }
    fn start_track(&self, source: Source, h: pb::AudioHeader) -> Result<Arc<Session>, Status> {
        if ![
            8000, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 192000,
        ]
        .contains(&h.sample_rate_hz)
            || ![1, 2].contains(&h.channels)
        {
            return Err(Status::invalid_argument("PCM16 需要有效采样率和 1/2 声道"));
        }
        let mut m = self.0.lock().unwrap();
        if !m.cfg.enabled {
            return Err(Status::failed_precondition("音频未启用，请更新 audio 配置"));
        }
        if let Some(previous) = &m.tracks[source as usize] {
            if source == Source::Voice && !previous.state.lock().unwrap().done {
                return Err(Status::resource_exhausted("已有喊话正在播放"));
            }
            previous.cancel();
        }
        let capacity =
            (h.sample_rate_hz as usize * h.channels as usize * 2 * m.cfg.max_buffer_ms as usize)
                / 1000;
        let s = Arc::new(Session {
            state: Mutex::new(State {
                paused: false,
                offset_ms: 0,
                queue: VecDeque::with_capacity(capacity),
                eof: false,
                cancelled: false,
                done: false,
                received: 0,
                fraction: 0,
                priming: true,
                ends_at: None,
                status: pb::AudioStatus {
                    stream_id: uuid::Uuid::new_v4().to_string(),
                    phase: "buffering".into(),
                    simulated: m.simulated,
                    sample_rate_hz: h.sample_rate_hz,
                    channels: h.channels,
                    ..Default::default()
                },
            }),

            changed: Notify::new(),
            cfg: m.cfg.clone(),
            rate: h.sample_rate_hz,
            channels: h.channels,
            created: Instant::now(),
            first_pcm: Mutex::new(None),
        });
        if !m.worker_running {
            let player = self.clone();
            std::thread::Builder::new()
                .name("robot-audio".into())
                .spawn(move || player.mix())
                .map_err(|e| Status::internal(e.to_string()))?;
            m.worker_running = true;
        }
        m.tracks[source as usize] = Some(s.clone());
        Ok(s)
    }
    fn mix(&self) {
        let mut sink: Option<Sink> = None;
        loop {
            let (tracks, volume, simulated, cfg) = {
                let mut m = self.0.lock().unwrap();
                if m.tracks
                    .iter()
                    .flatten()
                    .all(|s| s.state.lock().unwrap().done)
                {
                    drop(sink.take());
                    m.worker_running = false;
                    return;
                }
                (
                    m.tracks.clone(),
                    m.volume.load(std::sync::atomic::Ordering::Relaxed),
                    m.simulated,
                    m.cfg.clone(),
                )
            };
            let mut mix = [0i32; 960];
            let mut frame_count = 0;
            let mut voice_frames = 0;
            // 先取喊话，只有实际有语音帧的部分才压低另外两路。
            for source in [Source::Voice, Source::Action, Source::Preset] {
                if let Some(track) = &tracks[source as usize] {
                    let (audible, output) = track.mix_block(
                        &mut mix,
                        voice_frames,
                        sink.as_ref().map_or(0.0, Sink::buffer_ms),
                    );
                    if source == Source::Voice {
                        voice_frames = audible;
                    }
                    frame_count = frame_count.max(output);
                }
            }
            if frame_count == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let result = (|| -> anyhow::Result<()> {
                if sink.is_none() {
                    sink = Some(Sink::open(&cfg, 48000, 2, simulated)?);
                }
                let samples: Vec<i16> = mix[..2 * frame_count]
                    .iter()
                    .map(|v| (v * volume as i32 / 100).clamp(-32768, 32767) as i16)
                    .collect();
                sink.as_mut().unwrap().write(&samples)?;
                if simulated {
                    std::thread::sleep(Duration::from_secs_f64(frame_count as f64 / 48000.0));
                }
                Ok(())
            })();
            if let Err(e) = result {
                eprintln!("音频输出失败：{e}");
                for track in tracks.iter().flatten() {
                    track.fail(&e);
                }
                sink = None;
            }
        }
    }
}

impl Session {
    fn frame_bytes(&self) -> usize {
        self.channels as usize * 2
    }
    fn bytes_ms(&self, ms: u32) -> usize {
        self.rate as usize * ms as usize / 1000 * self.frame_bytes()
    }
    fn ms(&self, n: usize) -> f64 {
        n as f64 * 1000.0 / (self.rate as f64 * self.frame_bytes() as f64)
    }
    pub fn status(&self) -> pb::AudioStatus {
        let s = self.state.lock().unwrap();
        let mut result = s.status.clone();
        result.buffered_ms = self.ms(s.queue.len());
        result.received_frames = s.received / self.frame_bytes() as u64;
        result
    }
    fn check(s: &State) -> Result<(), Status> {
        if !s.status.error.is_empty() {
            return Err(Status::unavailable(s.status.error.clone()));
        }
        if s.cancelled {
            return Err(Status::cancelled("音频已停止"));
        }
        if s.done || s.eof {
            return Err(Status::failed_precondition("音频流已结束"));
        }
        Ok(())
    }
    pub async fn push(&self, bytes: &[u8]) -> Result<(), Status> {
        if bytes.len() > 65536 {
            return Err(Status::invalid_argument("每包 PCM 最多 64 KiB"));
        }
        let mut offset = 0;
        while offset < bytes.len() {
            // 先注册通知再检查队列，避免消费者恰好取走数据时丢失唤醒。
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let n = {
                let mut s = self.state.lock().unwrap();
                Self::check(&s)?;
                let n = (self.bytes_ms(self.cfg.max_buffer_ms) - s.queue.len())
                    .min(bytes.len() - offset);
                if n > 0 {
                    let mut first = self.first_pcm.lock().unwrap();
                    if first.is_none() {
                        *first = Some(Instant::now());
                    }
                    s.queue.extend(&bytes[offset..offset + n]);
                    s.received += n as u64;
                    s.status.received_frames = s.received / self.frame_bytes() as u64;
                    s.status.peak_buffered_ms =
                        s.status.peak_buffered_ms.max(self.ms(s.queue.len()));
                }
                n
            };
            offset += n;
            if n == 0 {
                changed.await;
            }
        }
        Ok(())
    }
    pub async fn finish(&self) -> Result<pb::AudioStatus, Status> {
        {
            let mut s = self.state.lock().unwrap();
            Self::check(&s)?;
            if !s.received.is_multiple_of(self.frame_bytes() as u64) {
                return Err(Status::invalid_argument("PCM 尾部不足一个完整采样帧"));
            }
            s.eof = true;
        }
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let s = self.state.lock().unwrap();
                if s.done {
                    if !s.status.error.is_empty() {
                        return Err(Status::unavailable(s.status.error.clone()));
                    }
                    if s.cancelled {
                        return Err(Status::cancelled("音频已停止"));
                    }
                    return Ok(s.status.clone());
                }
            }
            changed.await;
        }
    }
    pub async fn interrupted(&self) -> Status {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let s = self.state.lock().unwrap();
                if let Err(e) = Self::check(&s) {
                    return e;
                }
            }
            changed.await;
        }
    }
    pub fn cancel(&self) {
        let mut s = self.state.lock().unwrap();
        if !s.done {
            s.cancelled = true;
            s.done = true;
            s.queue.clear();
            s.status.phase = "cancelled".into();

            self.changed.notify_waiters();
        }
    }
    fn fail(&self, error: &anyhow::Error) {
        let mut s = self.state.lock().unwrap();
        if !s.done {
            s.done = true;
            s.status.phase = "failed".into();
            s.status.error = error.to_string();
            self.changed.notify_waiters();
        }
    }

    fn mix_block(
        &self,
        mix: &mut [i32; 960],
        duck_frames: usize,
        buffer_ms: f64,
    ) -> (usize, usize) {
        let mut s = self.state.lock().unwrap();
        if s.done || s.paused {
            return (0, 0);
        }
        let frame = self.frame_bytes();
        if s.eof && s.queue.len() < frame {
            let deadline = *s.ends_at.get_or_insert_with(|| {
                Instant::now() + Duration::from_secs_f64(buffer_ms / 1000.0)
            });
            if Instant::now() >= deadline {
                s.done = true;
                s.status.phase = if s.status.error.is_empty() {
                    "completed"
                } else {
                    "failed"
                }
                .into();
                self.changed.notify_waiters();
            }
            return (0, 0);
        }
        let initial = s.status.submitted_frames == 0;
        let threshold = if initial {
            self.cfg.prebuffer_ms
        } else {
            self.cfg.rebuffer_ms
        };
        if s.priming && !s.eof && s.queue.len() < self.bytes_ms(threshold) {
            if initial {
                return (0, 0);
            }
            s.status.silence_frames += u64::from(self.rate / 100);
            return (0, 480);
        }
        s.priming = false;
        let mut frames = 0;
        let before = s.queue.len();
        for (index, stereo) in mix.chunks_exact_mut(2).enumerate() {
            let available = s.queue.len() / frame;
            let next = s.fraction + self.rate;
            let advance = (next / 48000) as usize;
            if available == 0 || (!s.eof && available < advance.max(2)) {
                break;
            }
            for (ch, out) in stereo.iter_mut().enumerate() {
                let offset = (ch % self.channels as usize) * 2;
                let sample = |i| i32::from(i16::from_le_bytes([s.queue[i], s.queue[i + 1]]));
                let a = sample(offset);
                let b = if available > 1 {
                    sample(offset + frame)
                } else {
                    a
                };
                let v = a + ((i64::from(b - a) * i64::from(s.fraction)) / 48000) as i32;
                *out += if index < duck_frames { v / 4 } else { v };
            }
            s.fraction = next % 48000;
            s.queue.drain(..advance.min(available) * frame);
            frames += 1;
        }
        if frames > 0 && initial {
            s.status.start_latency_ms = self
                .first_pcm
                .lock()
                .unwrap()
                .unwrap_or(self.created)
                .elapsed()
                .as_secs_f64()
                * 1000.0;
        }
        s.status.device_buffer_ms = buffer_ms;
        s.status.submitted_frames += ((before - s.queue.len()) / frame) as u64;
        s.status.phase = if s.eof {
            "draining"
        } else if frames < 480 {
            s.status.rebuffer_count += 1;
            s.priming = true;
            "rebuffering"
        } else {
            "playing"
        }
        .into();
        self.changed.notify_waiters();
        (frames, if s.priming { 480 } else { frames })
    }
}

enum Sink {
    Simulated,
    #[cfg(target_os = "linux")]
    Alsa {
        pcm: alsa::pcm::PCM,
        buffer_ms: f64,
    },
}
impl Sink {
    fn open(cfg: &Audio, rate: u32, channels: u32, simulated: bool) -> anyhow::Result<Self> {
        if simulated {
            return Ok(Self::Simulated);
        }
        #[cfg(target_os = "linux")]
        {
            use alsa::{
                Direction, ValueOr,
                pcm::{Access, Format, HwParams, PCM},
            };
            let pcm = PCM::new(&cfg.device, Direction::Playback, true)?;
            let h = HwParams::any(&pcm)?;
            h.set_access(Access::RWInterleaved)?;
            h.set_format(Format::S16LE)?;
            h.set_channels(channels)?;
            h.set_rate(rate, ValueOr::Nearest)?;
            let actual_rate = h.get_rate()?;
            anyhow::ensure!(
                actual_rate == rate,
                "ALSA 采样率不匹配，请使用 plughw/plug 设备转换"
            );
            h.set_buffer_time_near(cfg.device_buffer_ms * 1000, ValueOr::Nearest)?;
            h.set_period_time_near(10000, ValueOr::Nearest)?;
            pcm.hw_params(&h)?;
            drop(h);
            let (frames, period) = pcm.get_params()?;
            let sw = pcm.sw_params_current()?;
            // 留出完整设备缓冲抵抗调度抖动，不能每次仅剩一个 period 才补数据。
            sw.set_start_threshold(frames.try_into()?)?;
            sw.set_avail_min(period.try_into()?)?;
            pcm.sw_params(&sw)?;
            drop(sw);
            let buffer_ms = frames as f64 * 1000.0 / rate as f64;
            Ok(Self::Alsa { pcm, buffer_ms })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (cfg, rate, channels);
            anyhow::bail!("ALSA 播放需要 Linux；本机开发请使用 --simulate");
        }
    }
    fn buffer_ms(&self) -> f64 {
        match self {
            Self::Simulated => 0.0,
            #[cfg(target_os = "linux")]
            Self::Alsa { buffer_ms, .. } => *buffer_ms,
        }
    }
    fn write(&mut self, samples: &[i16]) -> anyhow::Result<()> {
        #[cfg(target_os = "linux")]
        if let Self::Alsa { pcm, .. } = self {
            let io = pcm.io_i16()?;
            let mut offset = 0;
            let mut stalled = Instant::now();
            while offset < samples.len() {
                match io.writei(&samples[offset..]) {
                    Ok(n) if n > 0 => {
                        offset += n * 2;
                        stalled = Instant::now();
                    }
                    Ok(_) => std::thread::sleep(Duration::from_millis(2)),
                    Err(e) if e.errno() == libc::EAGAIN => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => pcm.try_recover(e, true)?,
                }
                anyhow::ensure!(stalled.elapsed() < Duration::from_secs(1), "声卡写入超时");
            }
            if pcm.state() == alsa::pcm::State::Prepared {
                pcm.start()?;
            }
        }
        let _ = samples;
        Ok(())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Self::Alsa { pcm, .. } = self {
            let _ = alsa::pcm::PCM::drop(pcm);
        }
    }
}

pub struct StreamGuard(pub Arc<Session>);

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn preset_wav_reaches_simulated_sink() {
        let path = std::env::temp_dir().join(format!("{}.wav", uuid::Uuid::new_v4()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..4000 {
            wav.write_sample(10i16).unwrap();
        }
        wav.finalize().unwrap();
        let mut cfg = crate::config::Config::defaults().audio;
        cfg.enabled = true;
        let player = Player::new(cfg, true);
        let session = player
            .play_wav(Source::Preset, &path, &tokio::runtime::Handle::current(), 0, true)
            .unwrap();
        let command = pb::SpeakerRequest {
            expected_stream: session.status().stream_id,
            paused: Some(false),
            ..Default::default()
        };
        let paused = player.status().preset.unwrap();
        assert_eq!((paused.phase.as_str(), paused.duration_ms, paused.position_ms), ("paused", 250, 0));
        player.transport(&command, &tokio::runtime::Handle::current()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !session.state.lock().unwrap().done {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let status = session.status();
        assert_eq!(status.phase, "completed");
        assert_eq!(status.submitted_frames, 4000);
        drop(player);
        std::fs::remove_file(path).unwrap();
    }
}
impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
