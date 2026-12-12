use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::watch;
use uuid::Uuid;

use crate::rpc::{ApiError, Robot};

// 放宽公网弱网下的默认租约与底盘看门狗，真失联仍由 robotd 自动停机释权。
const DEFAULT_LEASE_TTL_MS: u32 = 5_000;
const DRIVE_TTL_MS: u32 = 600;

#[derive(Clone)]
struct Lease {
    token: String,
    epoch: String,
    ttl_ms: u32,
    seq: u64,
}

#[derive(Default)]
struct State {
    lease: Option<Lease>,
    generation: u64,
    stopping: bool,
    dropped: u64,
}

pub struct Control {
    pub robot: Robot,
    state: Mutex<State>,
    pub drive: watch::Sender<Value>,
}

impl Control {
    pub fn new(robot: Robot) -> Arc<Self> {
        Arc::new(Self {
            robot,
            state: Mutex::default(),
            drive: watch::channel(Value::Null).0,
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
            let Some(params) = self.prepare_drive(&msg) else {
                continue;
            };
            if let Err(e) = self.robot.call("drive", params).await {
                let mut state = self.state.lock().unwrap();
                if e.code() == tonic::Code::PermissionDenied
                    && state.lease.as_ref().is_some_and(|l| msg["epoch"] == l.epoch)
                {
                    state.lease = None;
                }
                state.dropped += 1;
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
        let result = self.robot.call("stop", json!({"latch":true})).await;
        if result.is_err()
            && let Some(lease) = lease
        {
            let _ = self
                .robot
                .call("release", json!({"token":lease.token}))
                .await;
        }
        self.state.lock().unwrap().stopping = false;
        Ok(result?)
    }

    pub async fn release(&self) {
        let lease = self.state.lock().unwrap().lease.take();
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
            "renew" | "release" | "targets" | "run_action" | "cancel_action" | "zero_neck" | "set_capture" | "set_uplink"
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
        if method == "get_capture" {
            return crate::media::CaptureSettings::load().map(|s| json!(s))
                .map_err(|e| ApiError::new("INTERNAL", &e.to_string()));
        }
        if method == "set_capture" {
            let settings: crate::media::CaptureSettings = serde_json::from_value(Value::Object(params))
                .map_err(|e| ApiError::new("INVALID_ARGUMENT", &e.to_string()))?;
            settings.save().map_err(|e| ApiError::new("INVALID_ARGUMENT", &e.to_string()))?;
            return Ok(json!(settings));
        }
        if matches!(method, "get_uplink" | "set_uplink") {
            use tokio::io::AsyncWriteExt;
            use std::process::Stdio;
            params.remove("token");
            let mut child = tokio::process::Command::new("sudo")
                .args(["-n", "/usr/local/sbin/robot-uplink", method])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            child.stdin.take().unwrap().write_all(&serde_json::to_vec(&params).unwrap()).await
                .map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            let out = child.wait_with_output().await.map_err(|e| ApiError::new("UNAVAILABLE", &e.to_string()))?;
            if !out.status.success() { return Err(ApiError::new("FAILED_PRECONDITION", &String::from_utf8_lossy(&out.stderr))); }
            return serde_json::from_slice(&out.stdout).map_err(|e| ApiError::new("INTERNAL", &e.to_string()));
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
                let ttl_ms =
                    response["ttl_ms"].as_u64().unwrap_or(DEFAULT_LEASE_TTL_MS as u64) as u32;
                let epoch = Uuid::new_v4().to_string();
                {
                    let mut s = self.state.lock().unwrap();
                    if !s.stopping && generation == s.generation {
                        s.lease = Some(Lease {
                            token,
                            epoch: epoch.clone(),
                            ttl_ms,
                            seq: 0,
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
