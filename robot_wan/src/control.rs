use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;

use crate::navigation::Navigation;
use crate::rpc::{ApiError, Robot};
use std::time::{Duration, Instant};

// 放宽公网弱网下的默认租约与底盘看门狗，真失联仍由 robotd 自动停机释权。
const DEFAULT_LEASE_TTL_MS: u32 = 5_000;
const DRIVE_TTL_MS: u32 = 600;

#[derive(Clone)]
struct Lease {
    token: String,
    epoch: String,
    ttl_ms: u32,
    seq: u64,
    arm_seq: u64,
}

#[derive(Default)]
struct State {
    lease: Option<Lease>,
    generation: u64,
    stopping: bool,
    dropped: u64,
    last_drive: Option<Instant>,
    arm_dropped: u64,
    arm_error: String,
}

pub struct Control {
    pub robot: Robot,
    ffmpeg: String,
    state: Mutex<State>,
    pub drive: watch::Sender<Value>,
    pub arms: watch::Sender<Value>,
    pub nav: Navigation,
    started: Instant,
}

impl Control {
    pub fn new(robot: Robot, ffmpeg: String) -> Arc<Self> {
        Arc::new(Self {
            robot,
            ffmpeg,
            state: Mutex::default(),
            drive: watch::channel(Value::Null).0,
            arms: watch::channel(Value::Null).0,
            nav: Navigation::default(),
            started: Instant::now(),
        })
    }

    pub fn snapshot(&self) -> (String, u64) {
        let state = self.state.lock().unwrap();
        let epoch = state
            .lease
            .as_ref()
            .map(|l| l.epoch.clone())
            .unwrap_or_default();
        (epoch, state.dropped)
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    pub fn offer_drive(&self, msg: Value) {
        let mut state = self.state.lock().unwrap();
        if !state.stopping
            && let Some(lease) = &mut state.lease
            && msg["epoch"] == lease.epoch
            && let Some(seq) = msg["seq"].as_u64().filter(|seq| *seq > lease.seq)
        {
            lease.seq = seq;
            self.drive.send_replace(msg);
        } else {
            state.dropped += 1;
        }
    }

    fn prepare_drive(&self, msg: &Value) -> Option<Value> {
        let mut state = self.state.lock().unwrap();
        if !state.stopping
            && let Some(lease) = &state.lease
            && msg["epoch"] == lease.epoch
            && let Some(mut chassis) = msg["chassis"].as_object().cloned()
        {
            chassis.insert("ttl_ms".into(), json!(DRIVE_TTL_MS));
            return Some(json!({"token":lease.token,"targets":{"chassis":chassis}}));
        }
        state.dropped += 1;
        None
    }

    pub async fn drive_loop(&self, mut rx: watch::Receiver<Value>) {
        while rx.changed().await.is_ok() {
            let msg = rx.borrow_and_update().clone();
            let Ok(_guard) = self.nav.gate.try_lock() else {
                continue;
            };
            if self.nav.active() || self.nav.mapping_pending() {
                continue;
            }
            let Some(params) = self.prepare_drive(&msg) else {
                continue;
            };
            self.state.lock().unwrap().last_drive = Some(Instant::now());
            if let Err(e) = self.robot.call("drive", params).await {
                let mut state = self.state.lock().unwrap();
                if e.code() == tonic::Code::PermissionDenied
                    && state
                        .lease
                        .as_ref()
                        .is_some_and(|l| msg["epoch"] == l.epoch)
                {
                    state.lease = None;
                }
                state.dropped += 1;
            }
        }
    }

    pub fn arm_status(&self) -> Value {
        let s = self.state.lock().unwrap();
        json!({"tick":self.started.elapsed().as_millis(),"dropped":s.arm_dropped,"error":s.arm_error})
    }

    pub fn offer_arms(&self, frame: Value) {
        let mut s = self.state.lock().unwrap();
        if !s.stopping
            && let Some(l) = &mut s.lease
            && frame["epoch"] == l.epoch
            && let Some(seq) = frame["seq"].as_u64().filter(|n| *n > l.arm_seq)
        {
            l.arm_seq = seq;
            self.arms.send_replace(frame);
        } else {
            s.arm_dropped += 1;
        }
    }

    fn arm_params(&self, frame: &Value) -> Option<Value> {
        // 回显最近一帧状态的车端时钟，不依赖客户端和树莓派校时。
        let age = self
            .started
            .elapsed()
            .as_millis()
            .checked_sub(frame["tick"].as_u64()? as u128)?;
        let s = self.state.lock().unwrap();
        let l = s.lease.as_ref()?;
        if age > 350 || frame["epoch"] != l.epoch || s.stopping {
            return None;
        }
        let mut targets = json!({});
        for side in ["left_arm", "right_arm"] {
            if let Some(joints) = frame.get(side) {
                targets[side] = json!({"joint_rad":joints,"duration_ms":60});
            }
        }
        Some(json!({"token":l.token,"targets":targets}))
    }

    pub async fn arm_loop(&self, mut rx: watch::Receiver<Value>) {
        let mut next = tokio::time::Instant::now();
        while rx.changed().await.is_ok() {
            tokio::time::sleep_until(next).await;
            let frame = rx.borrow_and_update().clone();
            let Some(params) = self.arm_params(&frame) else {
                self.state.lock().unwrap().arm_dropped += 1;
                continue;
            };
            next = tokio::time::Instant::now() + Duration::from_millis(50);
            let result = self.robot.call("drive", params).await;
            let mut s = self.state.lock().unwrap();
            s.arm_error.clear();
            if let Err(err) = result {
                s.arm_dropped += 1;
                s.arm_error = err.message().into();
            }
        }
    }

    pub async fn stop(&self) -> Result<Value, ApiError> {
        let lease = {
            let mut s = self.state.lock().unwrap();
            s.generation += 1;
            s.stopping = true;
            s.lease.take()
        };
        let (result, nav) = tokio::join!(
            self.robot.call("stop", json!({"latch":true})),
            self.nav.cancel()
        );
        if result.is_err()
            && let Some(lease) = lease
        {
            let _ = self
                .robot
                .call("release", json!({"token":lease.token}))
                .await;
        }
        self.state.lock().unwrap().stopping = false;
        nav.map_err(unavailable)?;
        Ok(result?)
    }

    pub async fn release(&self) {
        let lease = self.state.lock().unwrap().lease.take();
        if let Err(e) = self.nav.cancel().await {
            eprintln!("导航停止未确认：{e}");
        }
        if let Some(lease) = lease {
            let _ = self
                .robot
                .call("release", json!({"token":lease.token}))
                .await;
        }
    }

    pub async fn call(
        &self,
        method: &str,
        params: Value,
        generation: u64,
    ) -> Result<Value, ApiError> {
        if matches!(method, "stop" | "drive" | "get_audio_state") {
            return Err(ApiError::new("NOT_FOUND", "未知命令"));
        }
        let mut params = params
            .as_object()
            .cloned()
            .ok_or_else(|| ApiError::new("INVALID_ARGUMENT", "params 必须是对象"))?;
        let epoch = params.remove("epoch").unwrap_or_default();
        // 静默移除旧协议可能携带的 tick 字段，保持向后兼容。
        params.remove("tick");
        params.remove("session_id");
        params.remove("token");
        let uses_lease = matches!(
            method,
            "renew"
                | "release"
                | "targets"
                | "run_action"
                | "cancel_action"
                | "zero_neck"
                | "set_capture"
                | "set_uplink"
                | "set_ai"
                | "nav_task"
                | "sound_file"
        );
        if uses_lease || method == "acquire" {
            let state = self.state.lock().unwrap();
            if state.stopping || generation != state.generation {
                return Err(ApiError::new("FAILED_PRECONDITION", "急停已中断命令"));
            }
            if uses_lease {
                // 不再本地重复判断 deadline，统一由 robotd 裁决租约是否过期。
                let lease = state
                    .lease
                    .as_ref()
                    .filter(|l| epoch == l.epoch)
                    .ok_or_else(|| ApiError::new("PERMISSION_DENIED", "接管已失效"))?;
                params.insert("token".into(), json!(lease.token));
            }
        }
        if method == "nav_query" {
            return self
                .nav
                .query(Value::Object(params))
                .await
                .map_err(unavailable);
        }
        if method == "nav_task" {
            let _guard = self.nav.gate.lock().await;
            self.robot
                .call("renew", json!({"token":params["token"]}))
                .await?;
            if params["op"] != "stop" && params["op"] != "pause" {
                let state = self.robot.call("get_state", json!({})).await?;
                if params["op"] == "clear_cost" && !crate::navigation::parked(&state["devices"]["chassis"]) {
                    return Err(ApiError::new("FAILED_PRECONDITION", "需新鲜的驻车和静止反馈才能清除代价地图"));
                }
                if state["teaching_mask"].as_u64().unwrap_or(0) != 0
                    || state["action"].as_str().is_some_and(|a| !a.is_empty())
                    || self
                        .state
                        .lock()
                        .unwrap()
                        .last_drive
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(700))
                {
                    return Err(ApiError::new(
                        "FAILED_PRECONDITION",
                        "请先停止手动驾驶、动作或示教",
                    ));
                }
            }
            if generation != self.generation() {
                return Err(ApiError::new("ABORTED", "急停中断导航"));
            }
            return self
                .nav
                .task(Value::Object(params))
                .await
                .map_err(unavailable);
        }
        if method == "release" {
            self.nav.cancel().await.map_err(unavailable)?;
        }
        if self.nav.active()
            && (matches!(method, "run_action" | "update_config")
                || params.contains_key("teaching")
                || params.get("targets").and_then(|t| t.get("waist")).is_some())
        {
            return Err(ApiError::new("FAILED_PRECONDITION", "请先停止导航"));
        }
        if matches!(method, "get_ai" | "set_ai") {
            let body = if method == "set_ai" {
                self.robot
                    .call("renew", json!({"token":params["token"]}))
                    .await?;
                json!({"settings":params["settings"]})
            } else {
                json!({})
            };
            return tokio::time::timeout(Duration::from_secs(2), ai_settings(body))
                .await
                .map_err(|_| ApiError::new("UNAVAILABLE", "车载语音服务超时"))?
                .map_err(unavailable);
        }
        if method == "get_capture" {
            return crate::media::CaptureSettings::load()
                .map(|s| json!(s))
                .map_err(|e| ApiError::new("INTERNAL", &e.to_string()));
        }
        if method == "set_capture" {
            let settings: crate::media::CaptureSettings =
                serde_json::from_value(Value::Object(params))
                    .map_err(|e| ApiError::new("INVALID_ARGUMENT", &e.to_string()))?;
            settings
                .save(&self.ffmpeg).await
                .map_err(|e| ApiError::new("INVALID_ARGUMENT", &e.to_string()))?;
            return Ok(json!(settings));
        }
        if matches!(method, "get_uplink" | "set_uplink") {
            use std::process::Stdio;
            use tokio::io::AsyncWriteExt;
            params.remove("token");
            let mut child = tokio::process::Command::new("sudo")
                .args(["-n", "/usr/local/sbin/robot-uplink", method])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&serde_json::to_vec(&params).unwrap())
                .await
                .map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            let out = child
                .wait_with_output()
                .await
                .map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            if !out.status.success() {
                return Err(ApiError::new(
                    "FAILED_PRECONDITION",
                    &String::from_utf8_lossy(&out.stderr),
                ));
            }
            return serde_json::from_slice(&out.stdout)
                .map_err(|e| ApiError::new("INTERNAL", &e.to_string()));
        }
        if method == "targets"
            && params
                .get("targets")
                .and_then(|v| v.get("chassis"))
                .is_some()
        {
            return Err(ApiError::new("INVALID_ARGUMENT", "底盘目标使用 drive.v1"));
        }
        if method == "acquire" {
            params.insert("owner".into(), json!("wan/desktop"));
            if params.get("ttl_ms").is_none_or(Value::is_null) {
                params.insert("ttl_ms".into(), json!(DEFAULT_LEASE_TTL_MS));
            }
        }
        let response = self.robot.call(method, Value::Object(params)).await;
        if let Err(ref e) = response
            && uses_lease
            && e.code() == tonic::Code::PermissionDenied
        {
            let mut state = self.state.lock().unwrap();
            if state.lease.as_ref().is_some_and(|l| epoch == l.epoch) {
                state.lease = None;
            }
        }
        let response = response?;
        match method {
            "acquire" => {
                let token = response["token"].as_str().unwrap_or_default().to_owned();
                let ttl_ms = response["ttl_ms"]
                    .as_u64()
                    .unwrap_or(DEFAULT_LEASE_TTL_MS as u64) as u32;
                let epoch = Uuid::new_v4().to_string();
                {
                    let mut s = self.state.lock().unwrap();
                    if !s.stopping && generation == s.generation {
                        s.lease = Some(Lease {
                            token,
                            epoch: epoch.clone(),
                            ttl_ms,
                            seq: 0,
                            arm_seq: 0,
                        });
                        return Ok(json!({"epoch":epoch,"ttl_ms":ttl_ms}));
                    }
                }
                let _ = self.robot.call("release", json!({"token":token})).await;
                Err(ApiError::new("FAILED_PRECONDITION", "接管已中断"))
            }
            "renew" => {
                let mut state = self.state.lock().unwrap();
                let lease = state
                    .lease
                    .as_mut()
                    .filter(|l| epoch == l.epoch)
                    .ok_or_else(|| ApiError::new("PERMISSION_DENIED", "接管已失效"))?;
                if let Some(ttl_ms) = response["ttl_ms"].as_u64() {
                    lease.ttl_ms = ttl_ms as u32;
                }
                Ok(json!({"epoch":lease.epoch,"ttl_ms":lease.ttl_ms}))
            }
            "release" | "update_config" => {
                self.state.lock().unwrap().lease = None;
                Ok(response)
            }
            _ => Ok(response),
        }
    }
}

fn unavailable(e: anyhow::Error) -> ApiError {
    ApiError::new("UNAVAILABLE", &e.to_string())
}

async fn ai_settings(body: Value) -> anyhow::Result<Value> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{connect_async, tungstenite::Message};
    let (mut ws, _) = connect_async("ws://127.0.0.1:8091/settings").await?;
    ws.send(Message::text(body.to_string())).await?;
    let msg = ws
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("语音服务未应答"))??;
    let reply: Value = serde_json::from_slice(&msg.into_data())?;
    if let Some(error) = reply["error"].as_str() {
        anyhow::bail!("{error}");
    }
    Ok(reply)
}

#[cfg(test)]
#[tokio::test]
async fn arm_stream_uses_latest_fresh_targets_only() {
    let control = Control::new(Robot::new("127.0.0.1:50051", None).unwrap(), "ffmpeg".into());
    control.state.lock().unwrap().lease = Some(Lease {
        token: "test".into(), epoch: "a".into(), ttl_ms: 5000, seq: 0, arm_seq: 0,
    });
    let tick = control.arm_status()["tick"].clone();
    for (epoch, seq) in [("a", 1), ("a", 3), ("a", 2), ("old", 9)] {
        control.offer_arms(json!({"epoch":epoch, "seq":seq, "tick":tick,
            "left_arm":[0.1,0.2,0.3,0.4], "chassis":{"mode":"SPIN"}}));
    }
    let frame = control.arms.borrow().clone();
    assert_eq!(frame["seq"], 3);
    let params = control.arm_params(&frame).unwrap();
    assert_eq!(params["targets"], json!({"left_arm":{"joint_rad":frame["left_arm"], "duration_ms":60}}));
    assert_eq!(control.arm_status()["dropped"], 2);
    tokio::time::sleep(Duration::from_millis(360)).await;
    assert!(control.arm_params(&frame).is_none());
}
