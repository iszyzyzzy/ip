#[path = "robot_link/standby.rs"]
mod standby;
#[path = "robot_link/voice_channel.rs"]
mod voice_channel;
#[path = "robot_link/rescue.rs"]
mod rescue;
use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use robot_wan::{
    control::Control,
    gamepad::Gamepad,
    media::{self, Talk},
    rpc::{ApiError, Robot},
    shutdown,
};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use webrtc::{
    api::{
        APIBuilder,
        interceptor_registry::register_default_interceptors,
        media_engine::MediaEngine,
    },
    data_channel::{RTCDataChannel, data_channel_state::RTCDataChannelState},
    ice_transport::{ice_candidate::RTCIceCandidateInit, ice_server::RTCIceServer},
    interceptor::registry::Registry,
    peer_connection::{
        RTCPeerConnection, configuration::RTCConfiguration,
        peer_connection_state::RTCPeerConnectionState,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::{
        RTCRtpTransceiverInit,
        rtp_codec::{RTCRtpCodecCapability, RTPCodecType},
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    },
    track::track_local::track_local_static_sample::TrackLocalStaticSample,
};

#[derive(Clone, Parser)]
struct Args {
    #[arg(long)]
    signal: String,
    #[arg(long, default_value = "car-01")]
    robot_id: String,
    #[arg(long, default_value = "127.0.0.1:50051")]
    robotd: String,
    #[arg(long)]
    camera: Option<String>,
    #[arg(long, default_value = "v4l2", value_parser = ["v4l2", "lavfi"])]
    camera_format: String,
    #[arg(long)]
    mic: Option<String>,
    #[arg(long, default_value = "alsa", value_parser = ["alsa", "lavfi"])]
    mic_format: String,
    #[arg(long, default_value = "ffmpeg")]
    ffmpeg: String,
}

type ChannelRequest = (Arc<RTCDataChannel>, Value, u64);

struct Session {
    sid: String,
    standby: Option<standby::Link>,
    attach: standby::Attach,
    frames: watch::Receiver<Arc<webrtc::media::Sample>>,
    codec: media::VideoCodec,
    ended: mpsc::Sender<String>,
    pc: Arc<RTCPeerConnection>,
    control: Arc<Control>,
    talk: Arc<AsyncMutex<Talk>>,
    tasks: Vec<JoinHandle<()>>,
    microphone: Arc<Mutex<Option<JoinHandle<()>>>>,
    camera_negotiated: watch::Sender<bool>,
    mic_negotiated: watch::Sender<bool>,
}

fn answer(id: &Value, result: Result<Value, ApiError>) -> String {
    match result {
        Ok(value) => json!({"type":"reply","id":id,"result":value}),
        Err(error) => json!({"type":"reply","id":id,"error":error}),
    }
    .to_string()
}

async fn commands(
    mut rx: mpsc::Receiver<ChannelRequest>,
    control: Arc<Control>,
    talk: Arc<AsyncMutex<Talk>>,
    gamepad: Arc<Gamepad>,
    emergency: bool,
) {
    while let Some((channel, msg, generation)) = rx.recv().await {
        let method = msg["method"].as_str().unwrap_or_default();
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match method {
            "stop" if emergency => {
                let result = control.stop().await;
                talk.lock().await.abort().await;
                result
            }
            _ if emergency => continue,
            "talk.begin" if generation == control.generation() => {
                talk.lock().await.begin(&control.robot).await
            }
            "talk.begin" => Err(ApiError::new("FAILED_PRECONDITION", "急停已中断喊话")),
            "talk.end" => Ok(talk.lock().await.end()),
            "get_gamepad" => Ok(gamepad.status()),
            "set_gamepad" => gamepad.set_binding(&control.robot, &params).await,
            _ => control.call(method, params, generation).await,
        };
        let result = match result {
            Ok(mut value) if method == "nav_query" => {
                let op = msg["params"]["op"].as_str().unwrap_or_default();
                let mut meta = json!({});
                let payload = match op {
                    "image" | "live_image" if value.is_string() => value.take(),
                    "export" => {
                        meta["format"] = json!("archive");
                        meta["name"] = value["name"].take();
                        value["base64"].take()
                    }
                    "laser" | "walls" | "routes" | "roads" => {
                        meta["format"] = json!("json");
                        Value::String(value.to_string())
                    }
                    _ => Value::Null,
                };
                if let Value::String(text) = payload {
                    // 给控制续租留出带宽；每个分片都必须是完整 UTF-8。
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        if channel.ready_state() != RTCDataChannelState::Open { break; }
                        if channel.buffered_amount().await > 256 * 1024 {
                            tokio::time::sleep(Duration::from_millis(15)).await;
                            continue;
                        }
                        let n = rest.floor_char_boundary(24000.min(rest.len()));
                        let packet = json!({"type":"map_chunk","id":msg["id"],"data":&rest[..n]});
                        if channel.send_text(packet.to_string()).await.is_err() { break; }
                        rest = &rest[n..];
                    }
                    meta["length"] = json!(text.encode_utf16().count());
                    Ok(meta)
                } else {
                    Ok(value)
                }
            }
            other => other,
        };
        let _ = channel.send_text(answer(&msg["id"], result)).await;
    }
}

async fn push_state(
    control: Arc<Control>,
    channel: Arc<RTCDataChannel>,
    video: watch::Receiver<&'static str>,
    mic: watch::Receiver<&'static str>,
    talk: watch::Receiver<Value>,
    active: standby::Gate,
) {
    // 两条路上的迟到状态不能覆盖较新反馈。
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut timer = tokio::time::interval(Duration::from_millis(100));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        if channel.ready_state() == RTCDataChannelState::Closed {
            return;
        }
        if !standby::enabled(&active) || channel.ready_state() != RTCDataChannelState::Open
            || channel.buffered_amount().await != 0
        {
            continue;
        }
        let state = control.robot.call("get_state", json!({})).await;
        let (epoch, dropped) = control.snapshot();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        let mut message = json!({"dual":cfg!(target_os="linux"),"nav":control.nav.snapshot(),"arm_stream":control.arm_status(),"seq":seq,"epoch":epoch,"dropped_drive":dropped,
            "video":*video.borrow(),"mic":*mic.borrow(),"talk":talk.borrow().clone()});
        match state {
            Ok(state) => message["state"] = state,
            Err(error) => message["error"] = json!(ApiError::from(error)),
        }
        if channel.send_text(message.to_string()).await.is_err() {
            return;
        }
    }
}

async fn maintenance_link(pc: &RTCPeerConnection) -> bool {
    use webrtc::stats::StatsReportType::{CandidatePair, LocalCandidate};
    let stats = pc.get_stats().await.reports;
    let mut wired = false;
    // 多个候选对同时获提名时，不把维护口的码率带到蜂窝网络。
    for entry in stats.values() {
        let CandidatePair(pair) = entry else { continue };
        if !pair.nominated { continue; }
        // 维护口为独立 /30，浏览器可能用 mDNS 隐藏电脑端地址。
        match stats.get(&pair.local_candidate_id) {
            Some(LocalCandidate(local)) if local.ip == "192.168.77.1" => wired = true,
            _ => return false,
        }
    }
    wired
}

fn peer_api(codec: media::VideoCodec, settings: webrtc::api::setting_engine::SettingEngine) -> Result<webrtc::api::API> {
    let mut m = MediaEngine::default();
    m.register_codec(
        webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecParameters {
            capability: RTCRtpCodecCapability {
                mime_type: "audio/opus".into(),
                clock_rate: 48_000,
                channels: 2,
                sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
                ..Default::default()
            },
            payload_type: 111,
            ..Default::default()
        },
        RTPCodecType::Audio,
    )?;
    m.register_codec(
        webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecParameters {
            capability: codec.capability(),
            payload_type: 96,
            ..Default::default()
        },
        RTPCodecType::Video,
    )?;
    m.register_header_extension(
        webrtc::rtp_transceiver::rtp_codec::RTCRtpHeaderExtensionCapability {
            uri: "http://www.webrtc.org/experiments/rtp-hdrext/playout-delay".into(),
        },
        RTPCodecType::Video,
        None,
    )?;
    let registry = register_default_interceptors(Registry::new(), &mut m)?;
    Ok(APIBuilder::new()
        .with_setting_engine(settings)
        .with_media_engine(m)
        .with_interceptor_registry(registry)
        .build())
}

impl Session {
    async fn new(
        sid: String,
        servers: &Value,
        robot: Robot,
        args: &Args,
        ended: mpsc::Sender<String>,
        gamepad: Arc<Gamepad>,
    ) -> Result<Self> {
        let capture = media::CaptureSettings::load()?;
        let api = peer_api(capture.codec, Default::default())?;
        let ice_servers = servers
            .as_array()
            .context("ice_servers 必须为数组")?
            .iter()
            .map(|server| {
                let urls = server["urls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                RTCIceServer {
                    urls,
                    username: server["username"].as_str().unwrap_or_default().into(),
                    credential: server["credential"].as_str().unwrap_or_default().into(),
                    ..Default::default()
                }
            })
            .collect();
        let pc = Arc::new(api
            .new_peer_connection(RTCConfiguration {
                ice_servers,
                ..Default::default()
            })
            .await?);
        let control = Control::new(robot, args.ffmpeg.clone());
        let drive_rx = control.drive.subscribe();
        let drive_control = control.clone();
        let drive_task = tokio::spawn(async move { drive_control.drive_loop(drive_rx).await });
        let talk = Talk::default();
        let pcm = talk.pcm.clone();
        let talk_state = talk.status.subscribe();
        let talk = Arc::new(AsyncMutex::new(talk));
        let (video_state, video_rx) = watch::channel("inactive");
        let (mic_state, mic_rx) = watch::channel("inactive");
        let (rpc, rpc_rx) = mpsc::channel(16);
        // 文件、地图和点云应答不能排在同一串行队列的续租命令之前。
        let (bulk, bulk_rx) = mpsc::channel(8);
        let (stop, stop_rx) = mpsc::channel(1);
        let arms = control.clone();
        let arm_rx = control.arms.subscribe();
        let nav = control.clone();
        let monitor = control.clone();
        let mut tasks = vec![
            tokio::spawn(async move { arms.arm_loop(arm_rx).await }),
            tokio::spawn(async move { nav.nav.listen().await }),
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if !monitor.nav.active() { continue; }
                    let state = monitor.robot.call("get_state", json!({})).await;
                    if !state.is_ok_and(|s| s["owner"] == "wan/desktop" && s["lease_remaining_ms"].as_u64().unwrap_or(0) > 0)
                        && let Err(e) = monitor.nav.cancel().await {
                        eprintln!("失去控制权，导航停止未确认：{e}");
                    }
                }
            }),
            drive_task,
            tokio::spawn(commands(bulk_rx, control.clone(), talk.clone(), gamepad.clone(), false)),
            tokio::spawn(commands(
                rpc_rx,
                control.clone(),
                talk.clone(),
                gamepad.clone(),
                false,
            )),
            tokio::spawn(commands(
                stop_rx,
                control.clone(),
                talk.clone(),
                gamepad,
                true,
            )),
        ];
        let microphone = Arc::new(Mutex::new(None));
        let mic = microphone.clone();
        pc.on_track(Box::new(move |track, _, _| {
            let pcm = pcm.clone();
            let mut microphone = mic.lock().unwrap();
            if track.kind() == RTPCodecType::Audio && microphone.is_none() {
                *microphone = Some(tokio::spawn(media::microphone(track, pcm)));
            }
            Box::pin(async {})
        }));
        let (connected, mut connect_rx) = watch::channel(false);
        let mut mic_connect_rx = connected.subscribe();
        let (camera_negotiated, mut negotiated_rx) = watch::channel(false);
        let (mic_negotiated, mut mic_negotiated_rx) = watch::channel(false);
        if let Some(source) = &args.mic {
            let track = Arc::new(TrackLocalStaticSample::new(
                RTCRtpCodecCapability {
                    mime_type: "audio/opus".into(),
                    clock_rate: 48_000,
                    channels: 2,
                    sdp_fmtp_line: "minptime=10;useinbandfec=1".into(),
                    ..Default::default()
                },
                "mic".into(),
                "robot".into(),
            ));
            let transceiver = pc
                .add_transceiver_from_track(
                    track.clone(),
                    Some(RTCRtpTransceiverInit {
                        // Sendrecv 同时兼容全双工和仅听取车端音频，旧 APP 的 sendonly 会另建 Recvonly。
                        direction: RTCRtpTransceiverDirection::Sendrecv,
                        send_encodings: vec![],
                    }),
                )
                .await?;
            let sender = transceiver.sender().await;
            tasks.push(tokio::spawn(async move {
                while sender.read_rtcp().await.is_ok() {}
            }));
            let (packets, rx) = mpsc::channel(16);
            let source = if args.mic_format == "alsa" {
                match capture.mic.as_str() { "external" => "robot_external", "camera" => "robot_camera", "mix" => "robot_mixed", _ => source.as_str() }.to_owned()
            } else { source.clone() };
            let args = args.clone();
            tasks.push(tokio::spawn(async move {
                if mic_negotiated_rx.wait_for(|v| *v).await.is_err()
                    || mic_connect_rx.wait_for(|v| *v).await.is_err()
                {
                    return;
                }
                mic_state.send_replace("starting");
                media::mic(
                    &args.ffmpeg,
                    &args.mic_format,
                    &source,
                    packets,
                    mic_state,
                )
                .await;
            }));
            tasks.push(tokio::spawn(media::send_audio(track, rx)));
        }
        let (frames, frame_rx) = watch::channel(Default::default());
        let codec = capture.codec;
        if let Some(source) = &args.camera {
            let track = Arc::new(TrackLocalStaticSample::new(
                capture.codec.capability(),
                "camera".into(),
                // 遥控图传不应等待监听音轨的抖动缓冲。
                "robot-video".into(),
            ));
            let transceiver = pc
                .add_transceiver_from_track(
                    track.clone(),
                    Some(RTCRtpTransceiverInit {
                        direction: RTCRtpTransceiverDirection::Sendonly,
                        send_encodings: vec![],
                    }),
                )
                .await?;
            let sender = transceiver.sender().await;
            tasks.push(tokio::spawn(async move {
                while sender.read_rtcp().await.is_ok() {}
            }));
            let (changed, mut path) = watch::channel(());
            pc.dtls_transport().ice_transport().on_selected_candidate_pair_change(Box::new(move |_| {
                changed.send_replace(());
                Box::pin(async {})
            }));
            let video_pc = pc.clone();
            let source = source.clone();
            let args = args.clone();
            tasks.push(tokio::spawn(async move {
                if negotiated_rx.wait_for(|v| *v).await.is_err()
                    || connect_rx.wait_for(|v| *v).await.is_err()
                {
                    return;
                }
                let auto = args.camera_format == "v4l2" && capture.size == "1280x720" && capture.fps == 15;
                path.borrow_and_update();
                let mut wired = auto && maintenance_link(&video_pc).await;
                loop {
                    let mut settings = capture.clone();
                    if wired { settings.fps = 30; }
                    eprintln!("图传：{:?} {}，{} FPS，{} kbps，维护口加速={wired}",
                        settings.codec, settings.size, settings.fps, settings.rate(wired));
                    video_state.send_replace("starting");
                    let rx = frames.subscribe();
                    let camera = media::camera(&args.ffmpeg, &args.camera_format, &source,
                        settings, wired, frames.clone(), video_state.clone());
                    let send = media::send_video(track.clone(), rx);
                    tokio::pin!(camera, send);
                    let mut primary_done = false;
                    loop {
                        tokio::select! {
                            _ = &mut camera => return,
                            // 主路发送失败时，采集仍需供给备用链路。
                            _ = &mut send, if !primary_done => primary_done = true,
                            result = path.changed(), if auto => {
                                if result.is_err() { return; }
                                let next = maintenance_link(&video_pc).await;
                                if wired != next {
                                    wired = next;
                                    break;
                                }
                            }
                        }
                    }
                }
            }));
        }
        let close_sid = sid.clone();
        let close_tx = ended.clone();
        pc.on_peer_connection_state_change(Box::new(move |state| {
            let tx = close_tx.clone();
            let sid = close_sid.clone();
            if state == RTCPeerConnectionState::Connected {
                connected.send_replace(true);
            }
            Box::pin(async move {
                if matches!(
                    state,
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
                ) {
                    let _ = tx.try_send(sid);
                }
            })
        }));
        let ctrl = control.clone();
        let attach: standby::Attach = Arc::new(move |pc, gate| {
            let ctrl = ctrl.clone();
            let (rpc, bulk, stop) = (rpc.clone(), bulk.clone(), stop.clone());
            let (video_rx, mic_rx, talk_state) = (video_rx.clone(), mic_rx.clone(), talk_state.clone());
            pc.on_data_channel(Box::new(move |channel| {
                let gate = gate.clone();
                let control = ctrl.clone();
                let rpc = rpc.clone();
                let bulk = bulk.clone();
                let stop = stop.clone();
                let video = video_rx.clone();
                let mic = mic_rx.clone();
                let talk = talk_state.clone();
                Box::pin(async move {
                    let label = channel.label();
                    if label == "pulse.v1" {
                        standby::pulse(channel, gate);
                        return;
                    }
                    if label == "ssh.v1" {
                        rescue::attach(channel);
                        return;
                    }
                    if label == "voice.v1" {
                        voice_channel::attach(channel, control.robot.clone()).await;
                        return;
                    }
                    if label == "state.v1" {
                        tokio::spawn(push_state(control, channel, video, mic, talk, gate));
                        return;
                    }
                    if !matches!(label, "arm.v1" | "drive.v1" | "stop.v1" | "rpc.v1") {
                        return;
                    }
                    let weak = Arc::downgrade(&channel);
                    channel.on_message(Box::new(move |message| {
                        let weak = weak.clone();
                        let control = control.clone();
                        let rpc = rpc.clone();
                        let bulk = bulk.clone();
                        let stop = stop.clone();
                        Box::pin(async move {
                            if !message.is_string || message.data.len() > 60_000 {
                                return;
                            }
                            let Ok(msg) = serde_json::from_slice::<Value>(&message.data) else {
                                return;
                            };
                            if !msg.is_object() {
                                return;
                            }
                            let Some(channel) = weak.upgrade() else {
                                return;
                            };
                            match channel.label() {
                                "drive.v1" => control.offer_drive(msg),
                                "arm.v1" => control.offer_arms(msg),
                                "stop.v1" => {
                                    let _ = stop.try_send((channel, msg, control.generation()));
                                }
                                _ => {
                                    let queue = if msg["method"] == "nav_query"
                                        && matches!(msg["params"]["op"].as_str(), Some("export" | "upload" | "walls" | "routes" | "roads" | "laser" | "image" | "live_image"))
                                    { &bulk } else { &rpc };
                                    if let Err(e) = queue.try_send((channel, msg, control.generation())) {
                                        let (channel, msg, _) = e.into_inner();
                                        let _ = channel
                                            .send_text(answer(
                                                &msg["id"],
                                                Err(ApiError::new("BUSY", "命令队列已满")),
                                            ))
                                            .await;
                                    }
                                }
                            }
                        })
                    }));
                })
            }));
        });
        attach(&pc, None);
        Ok(Self {
            sid,
            standby: None,
            frames: frame_rx,
            codec,
            ended,
            attach,
            pc,
            tasks,
            control,
            talk,
            microphone,
            camera_negotiated,
            mic_negotiated,
        })
    }

    async fn negotiate(&self, sdp: &str) -> Result<Value> {
        ensure!(
            self.pc.remote_description().await.is_none(),
            "每个会话只支持一个 offer"
        );
        self.pc
            .set_remote_description(RTCSessionDescription::offer(sdp.to_owned())?)
            .await?;
        let mut complete = self.pc.gathering_complete_promise().await;
        self.pc
            .set_local_description(self.pc.create_answer(None).await?)
            .await?;
        let transceivers = self.pc.get_transceivers().await;
        let receives_audio = transceivers
            .iter()
            .any(|t| t.kind() == RTPCodecType::Audio && t.current_direction().has_recv());
        self.talk
            .lock()
            .await
            .track_ready
            .store(receives_audio, Ordering::Relaxed);
        self.camera_negotiated.send_replace(
            transceivers
                .iter()
                .any(|t| t.kind() == RTPCodecType::Video && t.current_direction().has_send()),
        );
        self.mic_negotiated.send_replace(
            transceivers
                .iter()
                .any(|t| t.kind() == RTPCodecType::Audio && t.current_direction().has_send()),
        );
        complete.recv().await;
        let response = self.pc.local_description().await.context("尚无 answer")?;
        Ok(json!({"type":"answer","sid":self.sid,"sdp":response.sdp}))
    }

    fn disconnected(&self) -> bool {
        matches!(self.pc.connection_state(), RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed)
            && !self.standby.as_ref().is_some_and(|b| b.pc.connection_state() == RTCPeerConnectionState::Connected)
    }

    async fn close(self) {
        if let Some(b) = self.standby { b.close().await; }
        for task in &self.tasks {
            task.abort();
        }
        for task in self.tasks {
            let _ = task.await;
        }
        let microphone = self.microphone.lock().unwrap().take();
        if let Some(task) = microphone {
            task.abort();
            let _ = task.await;
        }
        self.control.release().await;
        self.talk.lock().await.abort().await;
        let _ = self.pc.close().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn connection(
    args: &Args,
    token: &str,
    robot: Robot,
    gamepad: Arc<Gamepad>,
    session: &mut Option<Session>,
    ended: &mpsc::Sender<String>,
    closed: &mut mpsc::Receiver<String>,
    quit: &mut watch::Receiver<bool>,
) -> Result<()> {
    let mut req = args.signal.as_str().into_client_request()?;
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse()?);
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(15), connect_async(req)).await??;
    let mut hello = json!({
        "type": "robot.hello",
        "robot_id": args.robot_id,
        "version": 1,
        "capabilities": {"audio": true, "video": args.camera.is_some(), "mic": args.mic.is_some()}
    });
    if let Some(active) = session.as_ref() {
        hello["sid"] = json!(active.sid);
    }
    ws.send(Message::Text(hello.to_string().into())).await?;
    let result = async {
        loop {
            let msg = tokio::select! {
                _ = quit.changed() => break,
                Some(sid) = closed.recv() => {
                    if session.as_ref().is_some_and(|s| s.sid == sid && s.disconnected()) {
                        session.take().unwrap().close().await;
                        ws.send(Message::Text(json!({"type":"session.close","sid":sid}).to_string().into())).await?;
                    }
                    continue;
                },
                frame = tokio::time::timeout(Duration::from_secs(45), ws.next()) => {
                    match frame? {
                        Some(Ok(Message::Text(text))) => serde_json::from_str::<Value>(&text)?,
                        Some(Ok(Message::Ping(_))) => { ws.flush().await?; continue; },
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(e)) => return Err(e.into()),
                        _ => continue,
                    }
                }
            };
            let sid = msg["sid"].as_str().unwrap_or_default();
            match msg["type"].as_str() {
                Some("robot.ready") => eprintln!("车辆 {} 已上线", args.robot_id),
                Some("session.opened") => {
                    if let Some(old) = session.take() { old.close().await; }
                    *session = Some(Session::new(sid.into(), &msg["ice_servers"], robot.clone(),
                        args, ended.clone(), gamepad.clone()).await?);
                }
                Some("session.closed") if session.as_ref().is_some_and(|s| s.sid == sid) => {
                    session.take().unwrap().close().await;
                }
                Some(kind @ ("offer" | "ice")) if session.as_ref().is_some_and(|s| s.sid == sid) => {
                    let s = session.as_mut().unwrap();
                    if kind == "offer" && msg["sdp"]["standby"].is_string() {
                        let reply = s.standby_answer(&msg["sdp"]).await;
                        ws.send(Message::Text(reply.to_string().into())).await?;
                    } else if kind == "offer" {
                        let sdp = msg["sdp"].as_str().context("缺少 offer SDP")?;
                        let response = tokio::time::timeout(Duration::from_secs(30), s.negotiate(sdp)).await??;
                        ws.send(Message::Text(response.to_string().into())).await?;
                    } else {
                        let data = &msg["candidate"];
                        let candidate = if data.is_null() { RTCIceCandidateInit::default() }
                            else { serde_json::from_value(data.clone())? };
                        s.pc.add_ice_candidate(candidate).await?;
                    }
                }
                Some("error") => eprintln!("信令：{}", msg["error"]),
                _ => {}
            }
        }
        Ok(())
    }.await;
    // 信令断线不拆毁正在通信的 WebRTC 会话，交由主循环继续保活并在重连时恢复。
    let _ = tokio::time::timeout(Duration::from_millis(500), ws.close(None)).await;
    result
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let token = std::env::var("WAN_ROBOT_TOKEN")?;
    ensure!(!token.is_empty(), "WAN_ROBOT_TOKEN 不能为空");
    let robot = Robot::new(&args.robotd, std::env::var("ROBOTD_API_TOKEN").ok())?;
    let gamepad = Arc::new(Gamepad::load());
    let pad = gamepad.clone();
    let local = robot.clone();
    let pad_task = tokio::spawn(async move { pad.run(local).await });
    let (stop, mut quit) = watch::channel(false);
    tokio::spawn(async move {
        shutdown().await;
        stop.send_replace(true);
    });
    let (ended, mut closed) = mpsc::channel::<String>(8);
    let mut session: Option<Session> = None;
    while !*quit.borrow() {
        if let Err(error) = connection(
            &args,
            &token,
            robot.clone(),
            gamepad.clone(),
            &mut session,
            &ended,
            &mut closed,
            &mut quit,
        )
        .await
        {
            eprintln!("信令断开：{error:#}");
        }
        if !*quit.borrow() {
            let retry = tokio::time::sleep(Duration::from_secs(2));
            tokio::pin!(retry);
            loop {
                tokio::select! {
                    _ = quit.changed() => break,
                    _ = &mut retry => break,
                    Some(sid) = closed.recv() => {
                        if session.as_ref().is_some_and(|s| s.sid == sid && s.disconnected()) {
                            session.take().unwrap().close().await;
                        }
                    }
                }
            }
        }
    }
    if let Some(session) = session.take() {
        session.close().await;
    }
    pad_task.abort();
    Ok(())
}
