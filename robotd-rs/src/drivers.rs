use crate::{
    config::{Arm, Config},
    eyes::v1 as ep,
    h7::Bridge,
    pb,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use serialport::SerialPort;
use std::{
    collections::HashMap,
    io::{Read, Write},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tonic::transport::{Channel, Endpoint};

pub trait Devices: Send {
    fn chassis_estop(&self) -> bool { false }
    fn clear_chassis_estop(&mut self) -> Result<()> {
        anyhow::bail!("当前设备不支持清除底盘急停")
    }
    fn parked_after_reset(&self) -> bool { false }
    fn begin(&mut self) -> Result<()>;
    fn apply(&mut self, t: &pb::Targets) -> Result<()>;
    fn teach(&mut self, index: usize, free: bool) -> Result<()>;
    fn configure_eyes(&mut self, settings: &Value, connect_tracking: bool) -> Result<()>;
    fn release_control(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn stop_chassis(&mut self) -> Result<()>;
    fn zero(&mut self, mask: u8) -> Result<()>;
    fn chassis(&mut self, t: &pb::ChassisTarget) -> Result<()>;
    fn poll(&mut self) -> Result<()>;
    fn snapshot(&self) -> Value;
}

#[derive(Default)]
pub struct Simulated {
    pub waist: Option<f64>,
    events: std::collections::VecDeque<Value>,
}
impl Simulated {
    fn record(&mut self, name: &str, value: Value) {
        if self.events.len() >= 32 {
            self.events.pop_front();
        }
        self.events
            .push_back(json!({"operation":name,"value":value}));
    }
}
impl Devices for Simulated {
    fn begin(&mut self) -> Result<()> {
        self.record("begin_control", Value::Null);
        Ok(())
    }
    fn apply(&mut self, t: &pb::Targets) -> Result<()> {
        if let Some(w) = t.waist {
            self.waist = Some(w.yaw_rad);
        }
        self.record("targets", serde_json::to_value(t)?);
        Ok(())
    }
    fn teach(&mut self, index: usize, free: bool) -> Result<()> {
        self.record("teach", json!({"arm":index, "free":free}));
        Ok(())
    }
    fn configure_eyes(&mut self, settings: &Value, connect_tracking: bool) -> Result<()> {
        self.record(
            "configure_eyes",
            json!({"settings": settings, "connect_tracking": connect_tracking}),
        );
        Ok(())
    }
    fn release_control(&mut self) -> Result<()> {
        self.chassis(&pb::ChassisTarget { mode: pb::ChassisMode::Park as i32, ..Default::default() })
    }
    fn stop(&mut self) -> Result<()> {
        self.record("stop", Value::Null);
        Ok(())
    }
    fn stop_chassis(&mut self) -> Result<()> {
        self.record("stop_chassis", Value::Null);
        Ok(())
    }
    fn zero(&mut self, mask: u8) -> Result<()> {
        self.record("zero_neck", json!(mask));
        Ok(())
    }
    fn chassis(&mut self, t: &pb::ChassisTarget) -> Result<()> {
        self.record("chassis", json!({"mode":t.mode,"data":chassis_payload(t)}));
        Ok(())
    }
    fn poll(&mut self) -> Result<()> {
        Ok(())
    }
    fn snapshot(&self) -> Value {
        let mut state = json!({"feedback_kind":"simulated","events":self.events});
        if let Some(angle) = self.waist {
            state["waist"] = json!({"online":true,"joint_position_rad":angle,"feedback_age_ms":0,"fault":"无",
                "feedback_time": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()});
        }
        state
    }
}

pub fn chassis_payload(t: &pb::ChassisTarget) -> [u8; 8] {
    let mut data = [0; 8];
    for (i, v) in [t.speed_m_s, t.yaw_rate_rad_s, 0.0, t.steering_rad]
        .iter()
        .enumerate()
    {
        data[i * 2..i * 2 + 2].copy_from_slice(&((*v * 1000.0).round() as i16).to_be_bytes());
    }
    data
}
pub fn servo_position_command(id: u8, position: u32) -> String {
    format!("#{id:03}P{position:04}T0001!")
}
fn u16be(d: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([d[i], d[i + 1]])
}
fn i16be(d: &[u8], i: usize) -> i16 {
    u16be(d, i) as i16
}
fn i32be(d: &[u8], i: usize) -> i32 {
    i32::from_be_bytes(d[i..i + 4].try_into().unwrap())
}
pub fn decode_chassis(id: u32, d: &[u8]) -> Option<(String, Value)> {
    if id == 0x291 && d.len() == 3 {
        return Some((
            "mode".into(),
            json!({"mode":d[0],"switching":d[1]!=0,"drive_mode":d[2]}),
        ));
    }
    if id == 0x362 && d.len() == 4 {
        return Some((
            "battery_alarm".into(),
            json!({"alarm":&d[..2],"warning":&d[2..]}),
        ));
    }
    if d.len() != 8 {
        return None;
    }
    let (key, v) = match id {
        0x211 => (
            "system".into(),
            json!({"state":d[0],"control_mode":d[1],"voltage_v":u16be(d,2) as f64/10.0,"fault_bits":i32be(d,4) as u32}),
        ),
        0x221 => (
            "motion".into(),
            json!({"speed_m_s":i16be(d,0) as f64/1000.0,"yaw_rate_rad_s":i16be(d,2) as f64/1000.0,"steering_raw_rad":i16be(d,6) as f64/1000.0}),
        ),
        0x271 | 0x281 => (
            if id == 0x271 {
                "wheel_angles"
            } else {
                "wheel_speeds"
            }
            .into(),
            json!({"values":(0..4).map(|i|i16be(d,i*2) as f64/1000.0).collect::<Vec<_>>()}),
        ),
        0x311 | 0x312 => (
            if id == 0x311 {
                "front_odometry"
            } else {
                "rear_odometry"
            }
            .into(),
            json!({"left_m":i32be(d,0) as f64/1000.0,"right_m":i32be(d,4) as f64/1000.0}),
        ),
        0x241 => (
            "remote".into(),
            json!({"swa":d[0]&3,"swb":(d[0]>>2)&3,"swc":(d[0]>>4)&3,"swd":(d[0]>>6)&3,"axes":d[1..6].iter().map(|v|*v as i8).collect::<Vec<_>>()}),
        ),
        0x361 => (
            "battery".into(),
            json!({"soc":d[0],"soh":d[1],"voltage_v":u16be(d,2) as f64/10.0,"current_a":i16be(d,4) as f64/10.0,"temperature_c":i16be(d,6) as f64/10.0}),
        ),
        0x251..=0x258 => (
            format!("motor_{}_fast", id - 0x250),
            json!({"rpm":i16be(d,0),"current_a":i16be(d,2) as f64/10.0,"position_counts":i32be(d,4)}),
        ),
        0x261..=0x268 => (
            format!("motor_{}_slow", id - 0x260),
            json!({"voltage_v":u16be(d,0) as f64/10.0,"driver_temperature_c":i16be(d,2),"motor_temperature_c":d[4] as i8,"status":d[5]}),
        ),
        _ => return None,
    };
    Some((key, v))
}

pub struct Servo {
    port: Box<dyn SerialPort>,
    cfg: Arm,
    pending: Option<(usize, Instant, Vec<u8>)>,
}
impl Servo {
    fn open(cfg: Arm) -> Result<Self> {
        let builder = serialport::new(&cfg.port, cfg.baudrate)
            .timeout(Duration::from_millis(5))
            .flow_control(serialport::FlowControl::None);
        #[cfg(target_os = "linux")]
        let mut port: Box<dyn SerialPort> = {
            use std::os::fd::AsRawFd;
            let p = builder.open_native()?;
            if cfg.direction_mode == "kernel" {
                #[repr(C)]
                struct Rs485 {
                    flags: u32,
                    before: u32,
                    after: u32,
                    padding: [u32; 5],
                }
                let mut settings = Rs485 {
                    flags: 1 | if cfg.rts_tx { 2 } else { 4 },
                    before: 1,
                    after: 0,
                    padding: [0; 5],
                };
                // 内核必须接管发送末位到 RTS 释放，不能再同时手动翻转。
                let r = unsafe { libc::ioctl(p.as_raw_fd(), 0x542f, &mut settings) };
                ensure!(
                    r == 0,
                    "UART 驱动不支持 RS485 RTS：{}",
                    std::io::Error::last_os_error()
                );
            }
            Box::new(p)
        };
        #[cfg(not(target_os = "linux"))]
        let mut port = {
            ensure!(cfg.direction_mode == "manual", "内核 RTS 模式需要 Linux");
            builder.open()?
        };
        if cfg.direction_mode == "manual" {
            port.write_request_to_send(!cfg.rts_tx)?;
        }
        Ok(Self {
            port,
            cfg,
            pending: None,
        })
    }
    fn send(&mut self, wire: &[u8]) -> Result<()> {
        let manual = self.cfg.direction_mode == "manual";
        let result: Result<()> = (|| {
            if manual {
                self.port.write_request_to_send(self.cfg.rts_tx)?;
            }
            self.port.write_all(wire)?;
            self.port.flush()?;
            Ok(())
        })();
        if manual {
            let release = self.port.write_request_to_send(!self.cfg.rts_tx);
            result?;
            release?;
        } else {
            result?;
        }
        Ok(())
    }
    fn target(&mut self, t: &pb::ArmTarget) -> Result<()> {
        for i in 0..4 {
            let j = &self.cfg.joints[i];
            self.send(
                format!(
                    "#{:03}P{:04}T{:04}!",
                    j.id,
                    j.pwm(t.joint_rad[i]),
                    t.duration_ms
                )
                .as_bytes(),
            )?;
        }
        Ok(())
    }
    fn manual(&mut self, t: &pb::ServoTarget) -> Result<()> {
        let j = &self.cfg.joints[t.joint_index as usize];
        // 恢复保持必须由操作者明确发起，不能因通信恢复就重放旧目标。
        if t.restore_hold {
            self.send(format!("#{:03}PULR!", j.id).as_bytes())
        } else {
            self.send(servo_position_command(j.id, t.position_pwm).as_bytes())
        }
    }
    fn stop(&mut self) -> Result<()> {
        let mut errors = Vec::new();
        for i in 0..4 {
            if let Err(e) = self.send(format!("#{:03}PDST!", self.cfg.joints[i].id).as_bytes()) {
                errors.push(e.to_string());
            }
        }
        self.pending = None;
        ensure!(errors.is_empty(), "{}", errors.join("；"));
        Ok(())
    }
    fn query(&mut self, index: usize) -> Result<()> {
        self.port.clear(serialport::ClearBuffer::Input)?;
        self.send(format!("#{:03}PRAD!", self.cfg.joints[index].id).as_bytes())?;
        self.pending = Some((
            index,
            Instant::now() + Duration::from_millis(self.cfg.timeout_ms),
            Vec::new(),
        ));
        Ok(())
    }
    // 半双工总线写运动指令前，先把在途的位置查询回包收完，避免总线冲突。
    fn finish_pending(&mut self) -> Result<Option<(usize, Value)>> {
        while self.pending.is_some() {
            if let Some(result) = self.poll()? {
                return Ok(Some(result));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(None)
    }
    fn poll(&mut self) -> Result<Option<(usize, Value)>> {
        let Some((index, end, buf)) = &mut self.pending else {
            return Ok(None);
        };
        let mut data = [0; 256];
        let n = self.port.bytes_to_read()?.min(256) as usize;
        let n = if n > 0 {
            self.port.read(&mut data[..n])?
        } else {
            0
        };
        let joint = &self.cfg.joints[*index];
        let mut found = None;
        for &b in &data[..n] {
            if b == b'#' {
                buf.clear();
            }
            if buf.len() >= 256 {
                buf.clear();
            }
            if matches!(b, b'!' | b'\r' | b'\n') {
                let text = String::from_utf8_lossy(buf);
                let prefix = format!("#{:03}P", joint.id);
                if let Some(value) = text.strip_prefix(&prefix) {
                    if let Some(err) = value.strip_prefix("ERR:") {
                        found = Some(json!({"error":err}));
                    } else if let Ok(pwm) = value.parse::<u16>()
                        && (500..=2500).contains(&pwm)
                    {
                        found = Some(json!({"id":joint.id,"pwm":pwm,"error":"",
                            "position_rad":(pwm as f64-joint.center_pwm as f64)/(joint.direction as f64*joint.pwm_per_rad)}));
                    }
                }
                buf.clear();
            } else {
                buf.push(b);
            }
        }
        if found.is_none() && Instant::now() >= *end {
            found = Some(json!({"error":"位置反馈超时"}));
        }
        if let Some(mut value) = found {
            value["feedback_time"] =
                json!(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64());
            let i = *index;
            self.pending = None;
            return Ok(Some((i, value)));
        }
        Ok(None)
    }
}
impl Drop for Servo {
    fn drop(&mut self) {
        if self.cfg.direction_mode == "manual" {
            let _ = self.port.write_request_to_send(!self.cfg.rts_tx);
        }
    }
}

type EyeClient = ep::eye_control_client::EyeControlClient<Channel>;

async fn connect_eye(target: &str, cfg: ep::Config) -> Result<EyeClient> {
    let channel = if let Some(path) = target.strip_prefix("unix:") {
        #[cfg(unix)]
        {
            let path = path.to_owned();
            Endpoint::try_from("http://[::]:50051")?
                .connect_with_connector(tower::service_fn(move |_| {
                    let path = path.clone();
                    async move {
                        tokio::net::UnixStream::connect(path)
                            .await
                            .map(hyper_util::rt::TokioIo::new)
                    }
                }))
                .await
                .context("连接 Unix socket")?
        }
        #[cfg(not(unix))]
        anyhow::bail!("此平台不支持眼屏 Unix socket：{path}");
    } else {
        Endpoint::from_shared(format!("http://{}", target.trim_start_matches("http://")))?
            .connect()
            .await
            .context("建立 TCP 连接")?
    };
    let track = cfg.mode == Some(ep::Mode::Ifacialmocap as i32)
        && cfg.phone_ip.as_ref().is_some_and(|ip| !ip.is_empty());
    let mut eye = EyeClient::new(channel);
    eye.configure(cfg).await.context("恢复眼屏配置")?;
    if track {
        eye.connect_tracking(ep::Empty {})
            .await
            .context("启动面捕")?;
    }
    Ok(eye)
}

const ARM_NAMES: [&str; 2] = ["left_arm", "right_arm"];
const RETRY: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub struct DeviceOffline(pub String);
impl std::fmt::Display for DeviceOffline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DeviceOffline {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChassisOwner {
    Host,
    Remote,
    AwaitAcquire,
}

impl ChassisOwner {
    fn observe(&mut self, id: u32, data: &[u8]) {
        // SWB 中/下由底盘直接接管，不能等待下一帧系统状态才让出控制。
        if data.len() == 8 && ((id == 0x241 && matches!((data[0] >> 2) & 3, 1 | 3))
            || (id == 0x211 && data[1] == 3))
        {
            *self = Self::Remote;
        }
    }

    fn can_return(chassis: &Value, fresh: bool) -> bool {
        let sys = &chassis["system"];
        fresh && chassis["remote"]["swb"] == 2 && sys["control_mode"] == 1
            && sys["state"] == 0 && sys["fault_bits"] == 0
    }
}

#[test]
fn remote_takeover_needs_fresh_switch_and_system_to_return() {
    for (id, data) in [(0x241, [4,0,0,0,0,0,0,0]), (0x241, [12,0,0,0,0,0,0,0]),
                       (0x211, [0,3,0,0,0,0,0,0])] {
        let mut owner = ChassisOwner::Host;
        owner.observe(id, &data);
        owner.observe(0x241, &[8,0,0,0,0,0,0,0]);
        assert_eq!(owner, ChassisOwner::Remote);
    }
    let mut c = json!({"remote":{"swb":2},"system":{"control_mode":1,"state":0,"fault_bits":0}});
    assert!(ChassisOwner::can_return(&c, true));
    assert!(!ChassisOwner::can_return(&c, false));
    c["remote"]["swb"] = json!(3);
    assert!(!ChassisOwner::can_return(&c, true));
    c["remote"]["swb"] = json!(2);
    c["system"]["fault_bits"] = json!(4);
    assert!(!ChassisOwner::can_return(&c, true));
}

pub struct Hardware {
    waist: Option<crate::waist::Waist>,
    cfg: Config,
    board: Option<Bridge>,
    arms: [Option<Servo>; 2],
    eye: Option<EyeClient>,
    eye_probe: Option<tokio::task::JoinHandle<Result<(EyeClient, ep::State)>>>,
    rt: tokio::runtime::Handle,
    state: Value,
    times: HashMap<String, Instant>,
    requested_mode: Option<i32>,
    chassis_owner: ChassisOwner,
    next_neck: Instant,
    next_arm: [Instant; 2],
    retry_arm: [Instant; 2],
    opening_arm: [Option<tokio::task::JoinHandle<Result<Servo>>>; 2],
    retry_board: Instant,
    opening_board: Option<tokio::task::JoinHandle<Result<(Bridge, Vec<u8>)>>>,
    retry_channel: [Instant; 2],
    channel_ready: [bool; 2],
    neck_configured: bool,
    neck_supported: bool,
    next_eye: Instant,
    poll_index: [usize; 2],
}
impl Hardware {
    pub fn connect(cfg: Config, rt: tokio::runtime::Handle) -> Result<Self> {
        let mut h = Self {
            waist: None,
            cfg,
            board: None,
            arms: [None, None],
            eye: None,
            eye_probe: None,
            rt,
            state: json!({"chassis":{},"neck":{},"left_arm":{},"right_arm":{},"eyes":{}}),
            times: HashMap::new(),
            requested_mode: None,
            chassis_owner: ChassisOwner::Host,
            next_neck: Instant::now(),
            next_arm: [Instant::now(); 2],
            retry_arm: [Instant::now(); 2],
            opening_arm: [None, None],
            retry_board: Instant::now(),
            opening_board: None,
            retry_channel: [Instant::now(); 2],
            channel_ready: [false; 2],
            neck_configured: false,
            neck_supported: false,
            next_eye: Instant::now(),
            poll_index: [0; 2],
        };
        h.poll()?;
        Ok(h)
    }
    fn offline(&mut self, key: &str, e: &anyhow::Error) {
        let message = format!("{e:#}");
        if self.state[key]["error"].as_str() != Some(&message) {
            eprintln!("{key} 离线：{message}");
        }
        self.state[key] = json!({"online":false, "error":message});
    }
    fn online(&mut self, key: &str) {
        eprintln!("{key} 已连接");
        self.state[key] = json!({"online":true});
    }
    fn unavailable(&self, key: &str) -> anyhow::Error {
        DeviceOffline(format!(
            "{key}：{}",
            self.state[key]["error"].as_str().unwrap_or("设备未就绪")
        ))
        .into()
    }
    fn arm_failed(&mut self, i: usize, e: anyhow::Error) -> anyhow::Error {
        if let Some(mut arm) = self.arms[i].take() {
            let _ = arm.stop();
        }
        self.offline(ARM_NAMES[i], &e);
        self.retry_arm[i] = Instant::now() + RETRY;
        self.unavailable(ARM_NAMES[i])
    }
    fn poll_arm(&mut self, i: usize, now: Instant) -> Result<()> {
        let cfg = if i == 0 {
            &self.cfg.left_arm
        } else {
            &self.cfg.right_arm
        };
        if !cfg.enabled || now < self.retry_arm[i] {
            return Ok(());
        }
        if self.arms[i].is_none() {
            let Some(task) = &self.opening_arm[i] else {
                let cfg = cfg.clone();
                let path = cfg.port.clone();
                self.opening_arm[i] = Some(self.rt.spawn_blocking(move || {
                    Servo::open(cfg).with_context(|| format!("打开 {path}"))
                }));
                return Ok(());
            };
            if !task.is_finished() {
                return Ok(());
            }
            let mut arm = self.rt.block_on(self.opening_arm[i].take().unwrap())??;
            arm.stop()?;
            self.arms[i] = Some(arm);
            self.online(ARM_NAMES[i]);
        }
        let arm = self.arms[i].as_mut().unwrap();
        if let Some((index, value)) = arm.poll()? {
            self.state[ARM_NAMES[i]][index.to_string()] = value;
        }
        if now >= self.next_arm[i] && arm.pending.is_none() {
            arm.query(self.poll_index[i])?;
            self.poll_index[i] = (self.poll_index[i] + 1) % 4;
            // 每个轮询周期只查一颗，回包未到时仍由 pending 阻止重发。
            self.next_arm[i] = now + Duration::from_millis(20);
        }
        Ok(())
    }
    fn disconnect_board(&mut self, e: anyhow::Error) {
        self.waist = None;
        self.state["waist"] = json!({"online":false});
        self.board = None;
        self.channel_ready = [false; 2];
        self.neck_configured = false;
        self.requested_mode = None;
        self.times.clear();
        self.offline("h7", &e);
        if self.cfg.chassis.enabled {
            self.offline("chassis", &e);
        }
        if self.cfg.neck.enabled {
            self.offline("neck", &e);
        }
        self.retry_board = Instant::now() + RETRY;
    }
    fn open_board(&mut self, now: Instant) {
        if self.board.is_some() || !(self.cfg.chassis.enabled || self.cfg.neck.enabled) {
            return;
        }
        if let Some(task) = &self.opening_board {
            if !task.is_finished() {
                return;
            }
            match self
                .rt
                .block_on(self.opening_board.take().unwrap())
                .map_err(anyhow::Error::from)
                .and_then(|r| r)
            {
                Ok((board, info)) => {
                    if info[..3] >= [1, 3, 8][..] && self.cfg.neck.channel == 2 {
                        match crate::waist::Waist::load() {
                            Ok(w) => self.waist = Some(w),
                            Err(e) => self.offline("waist", &e),
                        }
                    }
                    self.neck_supported = info[..3] >= [1, 1, 0][..];
                    self.board = Some(board);
                    self.online("h7");
                    self.state["h7"]["firmware"] =
                        json!(format!("{}.{}.{}", info[0], info[1], info[2]));
                    self.state["h7"]["board"] = json!(String::from_utf8_lossy(&info[8..]));
                    self.retry_channel = [now; 2];
                }
                Err(e) => self.disconnect_board(e),
            }
        } else if now >= self.retry_board {
            let cfg = self.cfg.h7.clone();
            self.opening_board = Some(self.rt.spawn_blocking(move || {
                let mut board =
                    Bridge::open(&cfg).with_context(|| format!("打开 H7 {}", cfg.port))?;
                let (_, info) = board.request(1, 0, vec![]).context("读取 H7 INFO")?;
                ensure!(info.len() >= 8, "H7 INFO 长度错误");
                Ok((board, info))
            }));
        }
    }
    fn channel_failed(&mut self, i: usize, e: anyhow::Error) -> anyhow::Error {
        let key = ["chassis", "neck"][i];
        if e.is::<crate::h7::AckTimeout>()
            || e.is::<std::io::Error>()
            || e.is::<serialport::Error>()
        {
            self.disconnect_board(e);
            return self.unavailable(key);
        }
        if self.channel_ready[i] && (i != 0 || self.chassis_owner != ChassisOwner::Remote)
            && let Some(b) = &mut self.board
        {
            let stopped = if i == 0 {
                b.send(self.cfg.chassis.channel, 0x111, &[0; 8])
            } else {
                b.motor_stop(self.cfg.neck.channel, if self.waist.is_some() { 7 } else { 3 })
            };
            if let Err(stop) = stopped {
                eprintln!("{key} 停止未确认：{stop:#}");
            }
        }
        self.offline(key, &e);
        if i == 1 && self.channel_ready[i] {
            let _ = self.stop_waist();
            self.neck_configured = false;
        }
        self.channel_ready[i] = false;
        self.retry_channel[i] = Instant::now() + RETRY;
        if i == 0 {
            self.times.clear();
            self.requested_mode = None;
        }
        self.unavailable(key)
    }
    fn init_channel(&mut self, i: usize) -> Result<()> {
        if i == 0 {
            self.board
                .as_mut()
                .unwrap()
                .configure(self.cfg.chassis.channel, 500000)?;
            if self.chassis_owner == ChassisOwner::Host {
                self.can(0x111, &[0; 8])?;
                self.can(0x421, &[1])?;
            }
        } else {
            ensure!(self.neck_supported, "颈部需要 H7 v1.1.0 或更新固件");
            let channel = self.cfg.neck.channel;
            let b = self.board.as_mut().unwrap();
            if !self.neck_configured {
                b.motor_stop(channel, if self.waist.is_some() { 7 } else { 3 })?;
                b.configure(channel, 1000000)?;
                let n = &self.cfg.neck;
                b.motor_tune(channel, 1, &n.yaw.tuning)?;
                b.motor_tune(channel, 2, &n.pitch.tuning)?;
                self.neck_configured = true;
            }
            if let Some(path) = std::env::var_os("ROBOTD_HEAD_ENCODERS") {
                #[derive(serde::Deserialize)]
                struct Axis {
                    encoder_range: [u16; 2],
                }
                #[derive(serde::Deserialize)]
                struct Calibration {
                    yaw: Axis,
                    pitch: Axis,
                }
                let file = std::fs::File::open(&path)
                    .map_err(|e| anyhow::anyhow!("打开云台端点文件 {path:?}：{e}"))?;
                let ranges: Calibration = serde_json::from_reader(file)?;
                for (id, axis) in [(1, ranges.yaw), (2, ranges.pitch)] {
                    b.restore_encoder_range(channel, id, axis.encoder_range)
                        .with_context(|| format!("恢复云台轴 {id} 机械中点"))?;
                }
                eprintln!("H7 已恢复偏航和俯仰机械中点");
            }
        }
        self.channel_ready[i] = true;
        self.online(["chassis", "neck"][i]);
        Ok(())
    }
    fn poll_eye(&mut self, now: Instant) {
        if !self.cfg.eyes.enabled {
            return;
        }
        if let Some(probe) = &self.eye_probe {
            if !probe.is_finished() {
                return;
            }
            let result = self
                .rt
                .block_on(self.eye_probe.take().unwrap())
                .map_err(anyhow::Error::from)
                .and_then(|r| r);
            match result {
                Ok((eye, state)) => {
                    if self.eye.is_none() {
                        eprintln!("眼屏已连接：{}", self.cfg.eyes.target);
                    }
                    self.eye = Some(eye);
                    self.state["eyes"] = json!(state);
                }
                Err(e) => {
                    self.eye = None;
                    let message = format!("眼屏 {}：{e:#}", self.cfg.eyes.target);
                    if self.state["eyes"]["error"].as_str() != Some(&message) {
                        eprintln!("{message}，1 秒后重连");
                    }
                    self.state["eyes"] = json!({"error":message});
                }
            }
            self.next_eye =
                now + Duration::from_millis(if self.eye.is_some() { 500 } else { 1000 });
        }
        if now < self.next_eye {
            return;
        }
        let client = self.eye.clone();
        let target = self.cfg.eyes.target.clone();
        let settings = self.cfg.eyes.settings.clone();
        if client.is_none() && self.state["eyes"]["error"].is_null() {
            self.state["eyes"] = json!({"error":format!("正在连接眼屏 {target}")});
        }
        // 眼屏掉线时，连接和探活超时不能占住底盘续期及急停的控制线程。
        self.eye_probe = Some(self.rt.spawn(async move {
            let mut client = match client {
                Some(client) => client,
                None => tokio::time::timeout(
                    Duration::from_secs(2),
                    connect_eye(&target, serde_json::from_value(settings)?),
                )
                .await
                .context("连接并配置眼屏超时")??,
            };
            let state =
                tokio::time::timeout(Duration::from_millis(300), client.get_state(ep::Empty {}))
                    .await
                    .context("读取眼屏状态超时")?
                    .context("读取眼屏状态")?
                    .into_inner();
            Ok((client, state))
        }));
    }

    fn finish_arm_pending(&mut self, i: usize) -> Result<&mut Servo> {
        let pending = self.arms[i]
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("手臂未连接"))?
            .finish_pending()?;
        if let Some((index, value)) = pending {
            self.state[if i == 0 { "left_arm" } else { "right_arm" }][index.to_string()] = value;
        }
        Ok(self.arms[i].as_mut().unwrap())
    }
    fn board(&mut self) -> Result<&mut Bridge> {
        self.board
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("H7 未连接"))
    }
    fn can(&mut self, id: u32, data: &[u8]) -> Result<()> {
        let ch = self.cfg.chassis.channel;
        self.board()?.send(ch, id, data)
    }
    fn stop_arms(&mut self) {
        for i in 0..2 {
            if let Some(arm) = &mut self.arms[i]
                && let Err(e) = arm.stop()
            {
                self.arm_failed(i, e);
            }
        }
    }
    fn can_return(&self) -> bool {
        let timeout = Duration::from_millis(self.cfg.chassis.feedback_timeout_ms);
        let fresh = ["remote", "system"].iter().all(|k| {
            self.times.get(*k).is_some_and(|t| t.elapsed() < timeout)
        });
        ChassisOwner::can_return(&self.state["chassis"], fresh)
    }
    fn stop_waist(&mut self) -> Result<()> {
        self.state["waist"]["online"] = json!(false);
        if let (Some(w), Some(b)) = (&mut self.waist, &mut self.board) {
            w.stop(b)?;
        }
        Ok(())
    }
    fn drive_chassis(&mut self, t: &pb::ChassisTarget) -> Result<()> {
        if self.chassis_owner == ChassisOwner::Remote
            || (self.chassis_owner == ChassisOwner::AwaitAcquire && t.mode != pb::ChassisMode::Park as i32)
        {
            return Ok(());
        }
        if self.requested_mode != Some(t.mode) {
            self.can(0x111, &[0; 8])?;
            self.can(0x141, &[t.mode as u8])?;
            self.requested_mode = Some(t.mode);
            self.times.remove("mode");
        }
        let ready = self.chassis_ready();
        self.can(0x111, &if ready { chassis_payload(t) } else { [0; 8] })?;
        self.state["chassis"]["ready"] = json!(ready);
        Ok(())
    }
    fn chassis_ready(&self) -> bool {
        let sys = &self.state["chassis"]["system"];
        let mode = &self.state["chassis"]["mode"];
        let fresh = ["system", "mode"].iter().all(|k| {
            self.times.get(*k).is_some_and(|t| {
                t.elapsed() < Duration::from_millis(self.cfg.chassis.feedback_timeout_ms)
            })
        });
        self.channel_ready[0] && self.chassis_owner == ChassisOwner::Host && fresh
            && sys["state"] == 0
            && sys["fault_bits"] == 0
            && sys["control_mode"] == 1
            && self.requested_mode.is_none_or(|m| mode["mode"] == m)
            && mode["switching"] == false
    }
    fn neck_status(&mut self) -> Result<()> {
        let channel = self.cfg.neck.channel;
        let (_, data) = self.board()?.request(0x11, channel, vec![])?;
        ensure!(data.len() == 68, "电机状态长度错误");
        let states = ["停止", "等待使能反馈", "位置控制", "故障停止"];
        let faults = [
            "无",
            "反馈超时或失去使能",
            "驱动故障",
            "总线不可用",
            "发送阻塞",
            "CDC 断开",
            "控制周期超时",
            "位置参考失效",
            "温度超限",
        ];
        // 旧客户端按 dm4310 读取俯仰状态，实装型号单独上报。
        for (i, (key, model, axis, unit)) in [
            ("gm6020", "GM6020", &self.cfg.neck.yaw, "A"),
            ("dm4310", "DM4340P", &self.cfg.neck.pitch, "Nm"),
        ]
        .into_iter()
        .enumerate()
        {
            let d = &data[i * 32..i * 32 + 32];
            ensure!(
                d[0] == i as u8 + 1
                    && (d[1] as usize) < states.len()
                    && (d[2] as usize) < faults.len(),
                "电机状态字段错误"
            );
            let f = |offset: usize| {
                f32::from_le_bytes(d[offset..offset + 4].try_into().unwrap()) as f64
            };
            let u = |offset: usize| u32::from_le_bytes(d[offset..offset + 4].try_into().unwrap());
            self.state["neck"][key] = json!({"model":model,"state":states[d[1] as usize],"fault":faults[d[2] as usize],"temperature_c":d[3],
                "position_rad":f(4),"joint_position_rad":(f(4)-axis.offset_rad)/axis.direction as f64,
                "position_deg":f(4).to_degrees(),"velocity_rad_s":f(8),"effort":f(12),"target_rad":f(16),"output":f(20),
                "feedback_time":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64(),
                "effort_unit":unit,"feedback_age_ms":if u(24)==u32::MAX {None} else {Some(u(24))},"tx_failures":u(28)});
        }
        self.state["neck"]["missed_control_ticks"] =
            json!(u32::from_le_bytes(data[64..].try_into().unwrap()));
        Ok(())
    }
}
impl Devices for Hardware {
    fn teach(&mut self, i: usize, free: bool) -> Result<()> {
        if self.arms[i].is_none() {
            return Err(self.unavailable(ARM_NAMES[i]));
        }
        if free {
            self.stop_waist()?;
        }
        let cmd = if free { "PULK" } else { "PULR" };
        self.finish_arm_pending(i)
            .and_then(|arm| {
                for index in 0..4 {
                    let id = arm.cfg.joints[index].id;
                    arm.send(format!("#{id:03}{cmd}!").as_bytes())?;
                }
                Ok(())
            })
            .map_err(|e| self.arm_failed(i, e))?;
        // 采集必须等卸力后的新位置，不能沿用松手前的反馈。
        self.state[ARM_NAMES[i]] = json!({"online":true});
        Ok(())
    }
    fn chassis_estop(&self) -> bool {
        self.state["chassis"]["system"]["fault_bits"].as_u64().unwrap_or(0) & 0x80 != 0
    }
    fn clear_chassis_estop(&mut self) -> Result<()> {
        let sys = &self.state["chassis"]["system"];
        anyhow::ensure!(self.channel_ready[0] && self.chassis_owner == ChassisOwner::Host
            && sys["control_mode"] == 1 && self.times.get("system").is_some_and(|t|
                t.elapsed() < Duration::from_millis(self.cfg.chassis.feedback_timeout_ms)),
            "需底盘指令模式且系统反馈正常");
        // 0x441/00 会清除全部非严重故障，不能顺带清掉其他报警。
        anyhow::ensure!(sys["fault_bits"] == 0x80, "存在其他底盘故障，拒绝清错");
        self.can(0x111, &[0; 8])?;
        self.can(0x441, &[0])?;
        self.times.remove("system");
        self.requested_mode = None;
        self.drive_chassis(&pb::ChassisTarget {
            mode: pb::ChassisMode::Park as i32,
            ..Default::default()
        })
    }
    fn parked_after_reset(&self) -> bool {
        self.requested_mode == Some(pb::ChassisMode::Park as i32) && self.chassis_ready()
    }
    fn begin(&mut self) -> Result<()> {
        if self.chassis_owner == ChassisOwner::AwaitAcquire && self.can_return() {
            self.chassis_owner = ChassisOwner::Host;
        }
        if self.channel_ready[0] && self.chassis_owner == ChassisOwner::Host
            && let Err(e) = self.can(0x421, &[1])
        {
            self.channel_failed(0, e);
        }
        Ok(())
    }
    fn apply(&mut self, t: &pb::Targets) -> Result<()> {
        if t.chassis.is_some() && !self.channel_ready[0] {
            return Err(self.unavailable("chassis"));
        }
        if t.waist.is_some() && (!self.channel_ready[1] || !self.waist.as_ref().is_some_and(|w| w.ready())) {
            return Err(self.unavailable("waist"));
        }
        if let Some(n) = &t.neck {
            if !self.channel_ready[1] {
                return Err(self.unavailable("neck"));
            }
            let yaw = n
                .yaw_rad
                .map(|v| v * self.cfg.neck.yaw.direction as f64 + self.cfg.neck.yaw.offset_rad);
            let pitch = n
                .pitch_rad
                .map(|v| v * self.cfg.neck.pitch.direction as f64 + self.cfg.neck.pitch.offset_rad);
            let channel = self.cfg.neck.channel;
            self.board()?
                .motor_position(channel, yaw, pitch)
                .map_err(|e| self.channel_failed(1, e))?;
        }
        for (i, t) in [&t.left_arm, &t.right_arm].into_iter().enumerate() {
            if let Some(t) = t {
                if self.arms[i].is_none() {
                    return Err(self.unavailable(ARM_NAMES[i]));
                }
                self.finish_arm_pending(i)
                    .and_then(|arm| arm.target(t))
                    .map_err(|e| self.arm_failed(i, e))?;
            }
        }
        if let Some(target) = &t.servo {
            let i = usize::from(target.right_arm);
            if self.arms[i].is_none() {
                return Err(self.unavailable(ARM_NAMES[i]));
            }
            self.finish_arm_pending(i)
                .and_then(|arm| arm.manual(target))
                .map_err(|e| self.arm_failed(i, e))?;
        }
        if t.eyes.is_some() || t.eye_expression.is_some() || t.blink.is_some() {
            let result: Result<()> = (|| {
                let eye = self
                    .eye
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("眼屏未连接"))?;
                if let Some(p) = &t.eyes {
                    self.rt.block_on(async {
                        tokio::time::timeout(Duration::from_millis(300), eye.set_pose(*p)).await
                    })??;
                }
                if let Some(expression) = t.eye_expression {
                    self.rt.block_on(async {
                        tokio::time::timeout(
                            Duration::from_millis(300),
                            eye.set_expression(ep::ExpressionRequest { expression }),
                        )
                        .await
                    })??;
                }
                if let Some(b) = &t.blink {
                    self.rt.block_on(async {
                        tokio::time::timeout(Duration::from_millis(300), eye.trigger_blink(*b))
                            .await
                    })??;
                }
                Ok(())
            })();
            if let Err(e) = result {
                return Err(DeviceOffline(format!(
                    "眼屏 {} 目标下发失败：{e:#}",
                    self.cfg.eyes.target
                ))
                .into());
            }
        }
        if let (Some(w), Some(b), Some(target)) = (&mut self.waist, &mut self.board, &t.waist) {
            w.target(b, target).map_err(|e| DeviceOffline(format!("腰部：{e}")))?;
        }
        Ok(())
    }
    fn configure_eyes(&mut self, settings: &Value, connect_tracking: bool) -> Result<()> {
        let cfg: ep::Config = serde_json::from_value(settings.clone())?;
        let eye = self
            .eye
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("眼屏未连接"))?;
        self.rt.block_on(async {
            tokio::time::timeout(Duration::from_millis(300), eye.configure(cfg)).await??;
            if connect_tracking {
                tokio::time::timeout(
                    Duration::from_millis(300),
                    eye.connect_tracking(ep::Empty {}),
                )
                .await??;
            }
            Ok::<_, anyhow::Error>(())
        })?;
        self.cfg.eyes.settings = settings.clone();
        Ok(())
    }
    fn release_control(&mut self) -> Result<()> {
        let parked = if self.channel_ready[0] {
            self.chassis(&pb::ChassisTarget {
                mode: pb::ChassisMode::Park as i32,
                ..Default::default()
            })
        } else {
            Ok(())
        };
        self.stop_arms();
        self.stop_waist().and(parked)
    }
    fn stop(&mut self) -> Result<()> {
        if self.channel_ready[0] {
            self.requested_mode = None;
            let _ = self.chassis(&pb::ChassisTarget {
                mode: pb::ChassisMode::Park as i32,
                ..Default::default()
            });
        }
        let channel = self.cfg.neck.channel;
        let mask = if self.waist.is_some() { 7 } else { 3 };
        if self.channel_ready[1]
            && let Err(e) = self.board()?.motor_stop(channel, mask)
        {
            self.channel_failed(1, e);
        }
        self.stop_arms();
        self.stop_waist()
    }
    fn stop_chassis(&mut self) -> Result<()> {
        if self.chassis_owner == ChassisOwner::Remote {
            return Ok(());
        }
        if !self.channel_ready[0] {
            return Err(self.unavailable("chassis"));
        }
        self.can(0x111, &[0; 8])
            .map_err(|e| self.channel_failed(0, e))
    }
    fn zero(&mut self, mask: u8) -> Result<()> {
        let channel = self.cfg.neck.channel;
        if !self.channel_ready[1] {
            return Err(self.unavailable("neck"));
        }
        self.board()?
            .motor_zero(channel, mask)
            .map_err(|e| self.channel_failed(1, e))
    }
    fn chassis(&mut self, t: &pb::ChassisTarget) -> Result<()> {
        if !self.channel_ready[0] {
            return Err(self.unavailable("chassis"));
        }
        self.drive_chassis(t).map_err(|e| self.channel_failed(0, e))
    }
    fn poll(&mut self) -> Result<()> {
        let now = Instant::now();
        self.open_board(now);
        if let Some(board) = &mut self.board
            && let Err(e) = board.poll()
        {
            self.disconnect_board(e);
        }
        if self.board.is_some() {
            for (i, enabled) in [self.cfg.chassis.enabled, self.cfg.neck.enabled]
                .into_iter()
                .enumerate()
            {
                if enabled
                    && self.board.is_some()
                    && !self.channel_ready[i]
                    && now >= self.retry_channel[i]
                    && let Err(e) = self.init_channel(i)
                {
                    self.channel_failed(i, e);
                }
            }
        }
        if let Some(b) = &mut self.board {
            for _ in 0..256 {
                let Some(p) = b.frames.pop_front() else { break };
                if p.channel != self.cfg.chassis.channel || p.flags != 0 || p.payload.len() < 9 {
                    continue;
                }
                let id = u32::from_le_bytes(p.payload[..4].try_into().unwrap());
                if let Some((key, value)) = decode_chassis(id, &p.payload[9..]) {
                    self.chassis_owner.observe(id, &p.payload[9..]);
                    self.state["chassis"][&key] = value;
                    self.times.insert(key, now);
                }
            }
            self.state["chassis"]["feedback_age_ms"] = json!(
                self.times
                    .iter()
                    .map(|(k, t)| (k.clone(), t.elapsed().as_millis()))
                    .collect::<HashMap<_, _>>()
            );
            self.state["chassis"]["host_rx_dropped"] = json!(b.dropped);
        }
        if self.chassis_owner == ChassisOwner::Remote {
            self.state["chassis"]["ready"] = json!(false);
            self.requested_mode = None;
            // 交还 CAN 后先驻车；旧租约里的运动目标不能跟着恢复。
            if self.channel_ready[0] && self.can_return() {
                self.chassis_owner = ChassisOwner::AwaitAcquire;
                let _ = self.chassis(&pb::ChassisTarget {
                    mode: pb::ChassisMode::Park as i32,
                    ..Default::default()
                });
            }
        }
        self.state["chassis"]["owner"] = json!(match self.chassis_owner {
            ChassisOwner::Host => "host",
            ChassisOwner::Remote => "remote",
            ChassisOwner::AwaitAcquire => "await_acquire",
        });
        self.state["chassis"]["ready"] = json!(self.chassis_ready());
        if self.channel_ready[1] && let (Some(w), Some(b)) = (&mut self.waist, &mut self.board) {
            if let Err(e) = w.poll(b, &mut self.state["waist"]) {
                let _ = w.stop(b);
                self.offline("waist", &e);
                return Err(self.unavailable("waist"));
            }
            self.state["waist"]["online"] = json!(w.ready());
        }
        if self.channel_ready[1] && now >= self.next_neck {
            if let Err(e) = self.neck_status() {
                self.channel_failed(1, e);
            }
            self.next_neck = now + Duration::from_millis(60);
        }
        for i in 0..2 {
            if let Err(e) = self.poll_arm(i, now) {
                self.arm_failed(i, e);
            }
        }
        self.poll_eye(now);
        Ok(())
    }
    fn snapshot(&self) -> Value {
        self.state.clone()
    }
}
impl Drop for Hardware {
    fn drop(&mut self) {
        if let Some(probe) = self.eye_probe.take() {
            probe.abort();
        }
        let _ = self.stop();
    }
}
