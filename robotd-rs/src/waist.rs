use crate::{h7::Bridge, pb};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STOP: [u8; 8] = [255, 255, 255, 255, 255, 255, 255, 0xfd];
const ENABLE: [u8; 8] = [255, 255, 255, 255, 255, 255, 255, 0xfc];
const SCALE: f64 = 25.0 / 65535.0;
const LIMIT: i32 = (std::f64::consts::FRAC_PI_2 / SCALE) as i32;

struct Goal {
    target: f64,
    command: f64,
    speed: f64,
    updated: Instant,
    enabled: bool,
    stalled_since: Option<Instant>,
    checkpoint: f64,
}

pub struct Waist {
    center: i32,
    actual: f64,
    status: u8,
    feedback: Option<Instant>,
    goal: Option<Goal>,
    next: Instant,
}

// 只读本次启动中已核对驱动器量程、静止位置和 H7 软限位的记录。
impl Waist {
    pub fn load() -> Result<Self> {
        let path = std::env::var_os("ROBOTD_WAIST_REFERENCE")
            .ok_or_else(|| anyhow::anyhow!("未配置腰部"))?;
        let r: Value = serde_json::from_reader(std::fs::File::open(path)?)?;
        let center: u16 = serde_json::from_value(r["center"].clone())?;
        ensure!(
            r["pmax"] == 12.5 && r["vmax"] == 10.0 && r["tmax"] == 28.0,
            "腰部量程不匹配"
        );
        Ok(Self {
            center: center.into(),
            actual: 0.,
            status: 0,
            feedback: None,
            goal: None,
            next: Instant::now(),
        })
    }

    pub fn observe(&mut self, d: &[u8], state: &mut Value) {
        if d.len() != 8 || d[0] & 15 != 1 {
            return;
        }
        self.status = d[0] >> 4;
        self.actual = (i32::from(u16::from_be_bytes([d[1], d[2]])) - self.center) as f64 * SCALE;
        self.feedback = Some(Instant::now());
        let error = state["error"].take();
        *state = json!({"joint_position_rad":self.actual,"status":self.status,"error":error,
            "torque_nm": (f64::from(u16::from_be_bytes([d[4]&15,d[5]]))/4095.0-0.5)*56.0,
            "feedback_time": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()});
    }

    pub fn ready(&self) -> bool {
        self.feedback
            .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
            && self.status <= 1
            && self.actual.abs() <= std::f64::consts::FRAC_PI_2
    }

    pub fn target(&mut self, w: &pb::WaistTarget) {
        let command = self.goal.as_ref().map_or(self.actual, |g| g.command);
        let speed = ((w.yaw_rad - command).abs() * 1000.0 / w.duration_ms.max(1) as f64).min(0.25);
        let old = self.goal.take();
        self.goal = Some(Goal {
            target: w.yaw_rad,
            command,
            speed,
            updated: old.as_ref().map_or_else(Instant::now, |g| g.updated),
            enabled: old.as_ref().is_some_and(|g| g.enabled),
            stalled_since: old.as_ref().and_then(|g| g.stalled_since),
            checkpoint: old.map_or(self.actual, |g| g.checkpoint),
        });
    }

    pub fn stop(&mut self, b: &mut Bridge) -> Result<()> {
        self.goal = None;
        self.feedback = None;
        b.send(2, 1, &STOP)
    }

    pub fn poll(&mut self, b: &mut Bridge) -> Result<()> {
        let now = Instant::now();
        if self.goal.is_some() && !self.ready() {
            self.stop(b)?;
            anyhow::bail!("腰部反馈过期、故障或越界");
        }
        if now < self.next {
            return Ok(());
        }
        self.next = now + Duration::from_millis(20);
        let Some(g) = &mut self.goal else {
            // 停止帧只取回位置，不在连接时自动上力。
            self.next = now + Duration::from_millis(50);
            return b.send(2, 1, &STOP);
        };
        if !g.enabled {
            g.enabled = true;
            g.updated = now;
            return b.send(2, 1, &ENABLE);
        }
        ensure!(self.status == 1, "腰部未使能");
        let step = g.speed * (now - g.updated).as_secs_f64().min(0.05);
        g.updated = now;
        // 不让时间轨迹跑在实轴前面，避免静摩擦阶段不断积累误差。
        ensure!((g.command - self.actual).abs() <= 0.10, "腰部跟随误差过大");
        let next = g.command + (g.target - g.command).clamp(-step, step);
        g.command = next.clamp(self.actual - 0.0175, self.actual + 0.0175);
        if (g.command - self.actual).abs() < 0.016 || (self.actual - g.checkpoint).abs() > 0.005 {
            g.checkpoint = self.actual;
            g.stalled_since = None;
        } else {
            ensure!(
                now - *g.stalled_since.get_or_insert(now) < Duration::from_millis(600),
                "腰部未跟随，已卸力"
            );
        }
        b.send(2, 1, &position(self.center, g.command))
    }
}

fn position(center: i32, rad: f64) -> [u8; 8] {
    let raw = center + ((rad / SCALE).round() as i32).clamp(-LIMIT, LIMIT);
    let [hi, lo] = (raw as u16).to_be_bytes();
    // MIT：速度、前馈均为零码。Kp≈80、Kd≈3.5，位置超前量减半，保持原位置项限幅。
    [hi, lo, 0x7f, 0xf2, 0x8f, 0xb3, 0x27, 0xff]
}

#[test]
fn endpoints_stay_inside_guard() {
    for sign in [-1, 0, 1] {
        let frame = position(34290, sign as f64 * std::f64::consts::FRAC_PI_2);
        assert_eq!(
            i32::from(u16::from_be_bytes([frame[0], frame[1]])),
            34290 + sign * 4117
        );
    }
}
