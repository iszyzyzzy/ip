use crate::{h7::Bridge, pb};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// 位置环、速度环和限位全部在 H7 上运行。树莓派只提交目标和续期。
pub struct Waist {
    feedback: Option<Instant>,
    next: Instant,
    active: bool,
}

impl Waist {
    pub fn load() -> Result<Self> {
        let path = std::env::var_os("ROBOTD_WAIST_REFERENCE")
            .ok_or_else(|| anyhow::anyhow!("未配置腰部"))?;
        let r: Value = serde_json::from_reader(std::fs::File::open(path)?)?;
        ensure!(
            r["pmax"] == 12.5 && r["vmax"] == 10.0 && r["tmax"] == 28.0,
            "腰部量程不匹配"
        );
        Ok(Self {
            feedback: None,
            next: Instant::now(),
            active: false,
        })
    }

    pub fn ready(&self) -> bool {
        self.feedback
            .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
    }

    pub fn target(&mut self, b: &mut Bridge, w: &pb::WaistTarget) -> Result<()> {
        let mut payload = (w.yaw_rad as f32).to_le_bytes().to_vec();
        payload.extend_from_slice(&(w.duration_ms as u16).to_le_bytes());
        if let Err(e) = b.request(0x18, 2, payload) {
            let _ = self.stop(b);
            return Err(e);
        }
        self.active = true;
        self.next = Instant::now();
        Ok(())
    }

    pub fn stop(&mut self, b: &mut Bridge) -> Result<()> {
        self.active = false;
        self.feedback = None;
        self.next = Instant::now();
        b.motor_stop(2, 4)
    }

    pub fn poll(&mut self, b: &mut Bridge, state: &mut Value) -> Result<()> {
        if Instant::now() < self.next {
            return Ok(());
        }
        let (_, d) = b.request(0x18, 2, vec![])?;
        ensure!(d.len() == 36, "腰部状态包长度错误");
        let value = |i: usize| f32::from_le_bytes(d[i..i + 4].try_into().unwrap());
        let age = u32::from_le_bytes(d[24..28].try_into().unwrap());
        let valid = d[0] & 0x80 != 0 && d[0] & 15 <= 1 && age <= 100 && d[3] < 80;
        self.feedback = valid.then(|| Instant::now() - Duration::from_millis(age.into()));
        let error = if d[2] != 0 {
            format!("腰部闭环故障 {}", d[2])
        } else if !valid {
            "腰部反馈或零位无效".into()
        } else {
            String::new()
        };
        *state = json!({"joint_position_rad":value(4),"velocity_rad_s":value(8),"torque_nm":value(12),
            "target_rad":value(16),"output_nm":value(20),"status":d[0]&15,"state":d[1],"fault":d[2],
            "temperature_c":d[3],"error":error,"feedback_age_ms":age,
            "feedback_time":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64()-age as f64/1000.0});
        self.next = Instant::now() + Duration::from_millis(35);
        ensure!(
            !self.active || (valid && matches!(d[1], 1 | 2)),
            "腰部闭环停止，故障码 {}",
            d[2]
        );
        Ok(())
    }
}
