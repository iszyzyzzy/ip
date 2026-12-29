use super::*;
use std::time::Instant;
use webrtc::ice::udp_mux::{UDPMux, UDPMuxDefault, UDPMuxParams};
use webrtc::ice::udp_network::UDPNetwork;
use webrtc::stats::StatsReportType::{CandidatePair, LocalCandidate};
use webrtc::turn::client::{Client as Turn, ClientConfig};
use webrtc::util::{Conn, conn::conn_disconnected_packet::DisconnectedPacketConn};

pub type Gate = Option<Arc<Mutex<Option<Instant>>>>;
pub type Attach = Arc<dyn Fn(&RTCPeerConnection, Gate) + Send + Sync>;

pub fn enabled(gate: &Gate) -> bool {
    gate.as_ref().is_none_or(|g| {
        g.lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    })
}

// 备用视频靠短期心跳续期，客户端消失时不继续消耗蜂窝流量。
pub fn pulse(channel: Arc<RTCDataChannel>, gate: Gate) {
    let weak = Arc::downgrade(&channel);
    channel.on_message(Box::new(move |msg| {
        let channel = weak.upgrade();
        if msg.is_string && msg.data.len() <= 32 {
            if let Some(gate) = &gate {
                *gate.lock().unwrap() = msg.data.starts_with(b"1:").then(Instant::now);
            }
        }
        Box::pin(async move {
            if let Some(channel) = channel
                && msg.data.len() <= 32
            {
                let _ = channel.send(&msg.data).await;
            }
        })
    }));
}

pub struct Link {
    relay: Option<(Turn, Arc<dyn Conn + Send + Sync>)>,
    pub pc: Arc<RTCPeerConnection>,
    mux: Arc<UDPMuxDefault>,
    tasks: Vec<JoinHandle<()>>,
}

impl Link {
    pub async fn close(self) {
        for task in self.tasks {
            task.abort();
        }
        let _ = self.pc.close().await;
        let _ = self.mux.close().await;
        if let Some((client, conn)) = self.relay {
            let _ = conn.close().await;
            let _ = client.close().await;
        }
    }
}

// 主路优先识别实际 ICE 本地地址；公网映射和中继地址按默认出口判断。
async fn alternate(pc: &RTCPeerConnection, sdp: &str) -> Result<(&'static str, std::net::IpAddr)> {
    let stats = pc.get_stats().await.reports;
    let ip = stats
        .values()
        .find_map(|entry| {
            let CandidatePair(pair) = entry else {
                return None;
            };
            if !pair.nominated {
                return None;
            }
            match stats.get(&pair.local_candidate_id) {
                Some(LocalCandidate(c)) => Some(c.ip.as_str()),
                _ => None,
            }
        })
        .context("主路尚未选定")?;
    ensure!(ip != "192.168.77.1", "维护口不启用双路");
    let list = tokio::process::Command::new("ip")
        .args(["-j", "address", "show", "up"])
        .output()
        .await?;
    let rows: Vec<Value> = serde_json::from_slice(&list.stdout)?;
    let addresses = |name: &str| {
        rows.iter()
            .find(|v| v["ifname"] == name)
            .and_then(|v| v["addr_info"].as_array())
    };
    let wifi = addresses("wlan0").context("无线网未启用")?;
    let cell = addresses("usb0").context("蜂窝未启用")?;
    ensure!(
        [wifi, cell]
            .iter()
            .all(|a| a.iter().any(|v| v["scope"] == "global")),
        "缺少双网地址"
    );
    let use_cell = if wifi.iter().any(|a| a["local"] == ip) {
        true
    } else if cell.iter().any(|a| a["local"] == ip) {
        false
    } else {
        let route = tokio::process::Command::new("ip")
            .args(["-j", "route", "get", "1.1.1.1"])
            .output()
            .await?;
        match serde_json::from_slice::<Value>(&route.stdout)?[0]["dev"].as_str() {
            Some("wlan0") => true,
            Some("usb0") => false,
            _ => anyhow::bail!("主路不是无线或蜂窝出口"),
        }
    };
    let (device, addrs) = if use_cell {
        ("usb0", cell)
    } else {
        ("wlan0", wifi)
    };
    let public_v6 = |ip: std::net::Ipv6Addr| ip.segments()[0] >> 13 == 1;
    let ipv6 = sdp
        .lines()
        .filter(|l| l.starts_with("a=candidate:"))
        .filter_map(|l| l.split_whitespace().nth(4)?.parse().ok())
        .any(public_v6);
    let addr = addrs
        .iter()
        .filter(|a| a["scope"] == "global")
        .filter_map(|a| a["local"].as_str()?.parse::<std::net::IpAddr>().ok())
        .filter(|a| match a {
            std::net::IpAddr::V6(v) => ipv6 && public_v6(*v),
            _ => true,
        })
        .max_by_key(|ip| ip.is_ipv6())
        .context("无匹配的备用地址")?;
    Ok((device, addr))
}

impl Session {
    pub async fn standby_answer(&mut self, offer: &Value) -> Value {
        let mut reply =
            json!({"type":"answer","sid":self.sid,"sdp":{"id":offer["id"],"standby":null}});
        if let Some(old) = self.standby.take() {
            old.close().await;
        }
        match self.open_standby(offer["standby"].as_str().unwrap()).await {
            Ok((sdp, device)) => {
                reply["sdp"]["standby"] = json!(sdp);
                reply["sdp"]["device"] = json!(device);
                eprintln!("备用链路已协商：{device}");
            }
            Err(e) => eprintln!("备用链路不可用：{e}"),
        }
        reply
    }

    async fn open_standby(&mut self, sdp: &str) -> Result<(String, &'static str)> {
        let (device, addr) = alternate(&self.pc, sdp).await?;
        let socket = tokio::net::UdpSocket::bind((addr, 0)).await?;
        // 仅过滤 ICE 地址仍可能走默认路由，必须同时限定实际发包网卡。
        #[cfg(target_os = "linux")]
        socket.bind_device(Some(device.as_bytes()))?;
        let answer = self.negotiate_backup(sdp, socket, device == "usb0").await?;
        Ok((answer, device))
    }

    async fn negotiate_backup(
        &mut self,
        sdp: &str,
        socket: tokio::net::UdpSocket,
        cellular: bool,
    ) -> Result<String> {
        // 一个 UDP mux 只对应一个候选地址，否则多个候选会竞争同一批 DTLS 包。
        let addr = socket.local_addr()?.ip();
        let mut settings = webrtc::api::setting_engine::SettingEngine::default();
        settings.set_ip_filter(Box::new(move |ip| ip == addr));
        let servers = self.pc.get_configuration().await.ice_servers;
        let turn = servers.iter().find_map(|server| {
            server
                .urls
                .iter()
                .find(|url| url.starts_with("turn:") && !url.contains("transport=tcp"))
                .map(|url| (server, url))
        });
        let mut relay = None;
        // 蜂窝私网地址无法直接回拨。普通 ICE 的 TURN 套接字会走默认出口，
        // 必须让中继分配也使用已绑定 usb0 的同一个套接字。
        let params = if let Some((server, url)) = turn.filter(|_| cellular && addr.is_ipv4()) {
            let url = webrtc::ice::url::Url::parse_url(url)?;
            let client = tokio::time::timeout(
                Duration::from_secs(3),
                Turn::new(ClientConfig {
                    stun_serv_addr: String::new(),
                    turn_serv_addr: format!("{}:{}", url.host, url.port),
                    username: server.username.clone(),
                    password: server.credential.clone(),
                    realm: String::new(),
                    software: String::new(),
                    rto_in_ms: 200,
                    conn: Arc::new(socket),
                    vnet: None,
                }),
            )
            .await??;
            client.listen().await?;
            let allocated = tokio::time::timeout(Duration::from_secs(5), client.allocate()).await;
            let conn = match allocated {
                Ok(Ok(conn)) => Arc::new(conn),
                _ => {
                    let _ = client.close().await;
                    anyhow::bail!("蜂窝 TURN 分配失败");
                }
            };
            settings.set_nat_1to1_ips(
                vec![conn.local_addr()?.ip().to_string()],
                webrtc::ice_transport::ice_candidate_type::RTCIceCandidateType::Host,
            );
            let params = UDPMuxParams::new(DisconnectedPacketConn::new(conn.clone()));
            relay = Some((client, conn as Arc<dyn Conn + Send + Sync>));
            eprintln!("备用链路：蜂窝 TURN 已分配");
            params
        } else {
            eprintln!(
                "备用链路：直连，客户端中继候选={}",
                sdp.contains(" typ relay")
            );
            UDPMuxParams::new(socket)
        };
        let mux = UDPMuxDefault::new(params);
        settings.set_udp_network(UDPNetwork::Muxed(mux.clone()));
        let api = peer_api(self.codec, settings)?;
        let pc = Arc::new(api.new_peer_connection(RTCConfiguration::default()).await?);
        let mut link = Link {
            relay,
            pc: pc.clone(),
            mux,
            tasks: vec![],
        };
        let gate = Some(Arc::new(Mutex::new(None)));
        (self.attach)(&pc, gate.clone());
        let ended = self.ended.clone();
        let sid = self.sid.clone();
        pc.on_peer_connection_state_change(Box::new(move |state| {
            eprintln!("备用链路 {device_addr}：{state:?}", device_addr = addr);
            if matches!(
                state,
                RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
            ) {
                let _ = ended.try_send(sid.clone());
            }
            Box::pin(async {})
        }));
        let track = Arc::new(TrackLocalStaticSample::new(
            self.codec.capability(),
            "camera".into(),
            "backup".into(),
        ));
        let negotiation = async {
            let sender = pc.add_track(track.clone()).await?;
            pc.set_remote_description(RTCSessionDescription::offer(sdp.into())?)
                .await?;
            let mut gathered = pc.gathering_complete_promise().await;
            pc.set_local_description(pc.create_answer(None).await?)
                .await?;
            gathered.recv().await;
            let answer = pc.local_description().await.context("无备用应答")?.sdp;
            ensure!(answer.contains("a=candidate:"), "备用接口无可用候选");
            Ok::<_, anyhow::Error>((sender, answer))
        };
        let result = tokio::time::timeout(Duration::from_secs(4), negotiation)
            .await
            .context("备用协商超时")
            .and_then(|v| v);
        let (sender, answer) = match result {
            Ok(v) => v,
            Err(e) => {
                link.close().await;
                return Err(e);
            }
        };
        link.tasks.push(tokio::spawn(async move {
            while sender.read_rtcp().await.is_ok() {}
        }));
        let mut frames = self.frames.clone();
        link.tasks.push(tokio::spawn(async move {
            let delays = [webrtc::rtp::extension::HeaderExtension::PlayoutDelay(
                Default::default(),
            )];
            while frames.changed().await.is_ok() {
                if enabled(&gate) {
                    let sample = frames.borrow_and_update().clone();
                    if track
                        .write_sample_with_extensions(&sample, &delays)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
        self.standby = Some(link);
        Ok(answer)
    }
}

#[tokio::test]
#[ignore = "需要 FFmpeg 和本机 UDP"]
async fn warm_backup_only_sends_video_on_demand() -> Result<()> {
    use tokio::time::timeout;
    let args = Args::parse_from([
        "test",
        "--signal",
        "unused",
        "--camera-format",
        "lavfi",
        "--camera",
        "testsrc2=size=640x480:rate=15",
    ]);
    let (end, _closed) = mpsc::channel(4);
    let mut session = Session::new(
        "test".into(),
        &json!([]),
        Robot::new("127.0.0.1:1", None)?,
        &args,
        end,
        Arc::new(Gamepad::load()),
    )
    .await?;
    let mut clients = vec![];
    for backup in [false, true] {
        let api = peer_api(session.codec, Default::default())?;
        let pc = api.new_peer_connection(Default::default()).await?;
        let (packets, mut recv) = mpsc::channel(4);
        pc.on_track(Box::new(move |track, _, _| {
            let packets = packets.clone();
            Box::pin(async move {
                while let Ok((rtp, _)) = track.read_rtp().await {
                    let _ = packets.try_send(rtp.header.sequence_number);
                }
            })
        }));
        pc.add_transceiver_from_kind(
            RTPCodecType::Video,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Recvonly,
                send_encodings: vec![],
            }),
        )
        .await?;
        let pulse = pc.create_data_channel("pulse.v1", None).await?;
        let (tx, mut rx) = mpsc::channel(1);
        pulse.on_message(Box::new(move |msg| {
            let _ = tx.try_send(msg.data);
            Box::pin(async {})
        }));
        let mut gather = pc.gathering_complete_promise().await;
        pc.set_local_description(pc.create_offer(None).await?)
            .await?;
        gather.recv().await;
        let offer = pc.local_description().await.unwrap().sdp;
        let answer = if backup {
            let ip = offer
                .lines()
                .filter(|l| l.starts_with("a=candidate:"))
                .find_map(|l| {
                    l.split_whitespace()
                        .nth(4)?
                        .parse::<std::net::Ipv4Addr>()
                        .ok()
                })
                .unwrap();
            let socket = tokio::net::UdpSocket::bind((ip, 0)).await?;
            session.negotiate_backup(&offer, socket, false).await?
        } else {
            session.negotiate(&offer).await?["sdp"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        pc.set_remote_description(RTCSessionDescription::answer(answer)?)
            .await?;
        timeout(Duration::from_secs(6), async {
            while pulse.ready_state() != RTCDataChannelState::Open {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .with_context(|| {
            format!(
                "探活通道未打开 backup={backup}, ICE={:?}, pc={:?}",
                pc.ice_connection_state(),
                pc.connection_state()
            )
        })?;
        if backup {
            pulse.send_text("0:1").await?;
            assert_eq!(
                timeout(Duration::from_secs(1), rx.recv()).await?.unwrap(),
                "0:1"
            );
            assert!(
                timeout(Duration::from_millis(350), recv.recv())
                    .await
                    .is_err()
            );
            pulse.send_text("1:2").await?;
        }
        timeout(Duration::from_secs(3), recv.recv())
            .await
            .context("未收到视频")?
            .context("视频结束")?;
        clients.push(pc);
    }
    session.close().await;
    for pc in clients {
        pc.close().await?;
    }
    Ok(())
}
