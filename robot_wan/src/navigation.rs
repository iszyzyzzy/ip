//! 松灵智导：固定连接车内网口，登录令牌与地图传输数据仅驻留本次会话。
mod maps;

use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_tungstenite::connect_async;

const HOST: &str = "10.7.5.99";

type Sample = Mutex<Option<(Instant, Value)>>;

#[derive(Default, serde::Serialize)]
struct Mapping {
    operation: String,
    pending: String,
    message: String,
    success: bool,
}

pub(crate) fn parked(c: &Value) -> bool {
    ["mode", "motion"].iter().all(|key| {
        c["feedback_age_ms"][*key]
            .as_u64()
            .is_some_and(|ms| ms < 300)
    }) && c["mode"]["mode"] == 3
        && c["mode"]["switching"] == false
        && c["motion"]["speed_m_s"].as_f64() == Some(0.0)
        && c["motion"]["yaw_rate_rad_s"].as_f64() == Some(0.0)
}

fn mapping(work: &Value) -> bool {
    work["robotStatus"] == 2 || work["robotMapStatus"] == 2
}

pub struct Navigation {
    http: Client,
    token: Mutex<String>,
    pose: Sample,
    work: Arc<Sample>,
    mapping: Arc<Mutex<Mapping>>,
    image: Sample,
    lasers: [Sample; 3],
    last_laser_query: Mutex<Option<Instant>>,
    upload: Mutex<maps::Upload>,
    active: AtomicBool,
    pub gate: tokio::sync::Mutex<()>,
}

impl Default for Navigation {
    fn default() -> Self {
        let builder = Client::builder();
        // 底盘使用 HTTP，专线断开时不能把登录信息发往蜂窝默认路由。
        #[cfg(target_os = "linux")]
        let builder = builder.interface("eth0");
        Self {
            http: builder
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
            token: Mutex::default(),
            pose: Mutex::default(),
            work: Default::default(),
            mapping: Default::default(),
            image: Default::default(),
            lasers: Default::default(),
            last_laser_query: Default::default(),
            upload: Default::default(),
            active: AtomicBool::new(false),
            gate: Default::default(),
        }
    }
}

fn data(reply: Value) -> Result<Value> {
    ensure!(
        reply["status"] == true,
        "{}",
        reply["msg"].as_str().unwrap_or("导航服务拒绝请求")
    );
    Ok(reply["data"].clone())
}

fn sample(slot: &Sample, seconds: u64) -> Value {
    slot.lock()
        .unwrap()
        .as_ref()
        .filter(|(t, _)| t.elapsed() < Duration::from_secs(seconds))
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}

impl Navigation {
    pub fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn mapping_pending(&self) -> bool {
        !self.mapping.lock().unwrap().pending.is_empty()
    }

    pub fn snapshot(&self) -> Value {
        json!({"connected":!self.token.lock().unwrap().is_empty(),"active":self.active(),
               "tools":true, "mapping":*self.mapping.lock().unwrap(),
               "pose":sample(&self.pose,3),"work":sample(&self.work,9)})
    }

    fn requested(&self, uri: &str) -> bool {
        if uri.starts_with("real_time_laser/") {
            return self
                .last_laser_query
                .lock()
                .unwrap()
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        }
        uri != "real_time_map_png" || mapping(&sample(&self.work, 9))
    }

    async fn feed(&self, uri: &str, slot: &Sample) {
        loop {
            if self.requested(uri)
                && !self.token.lock().unwrap().is_empty()
                && let Ok((mut ws, _)) = connect_async(format!("ws://{HOST}:6060/{uri}")).await
            {
                while let Ok(Some(Ok(frame))) =
                    tokio::time::timeout(Duration::from_secs(10), ws.next()).await
                {
                    if frame.is_close() || !self.requested(uri) {
                        break;
                    }
                    if let Ok(reply) = serde_json::from_slice(frame.into_data().as_ref())
                        && let Ok(value) = data(reply)
                    {
                        *slot.lock().unwrap() = Some((Instant::now(), value));
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    pub async fn listen(&self) {
        tokio::join!(
            self.feed("real_time_pose", &self.pose),
            self.feed("real_time_work_status", &self.work),
            self.feed("real_time_map_png", &self.image),
            self.feed("real_time_laser/front", &self.lasers[0]),
            self.feed("real_time_laser/back", &self.lasers[1]),
            self.feed("real_time_laser/camera", &self.lasers[2])
        );
    }

    fn authorized(&self, req: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder> {
        let token = self.token.lock().unwrap().clone();
        ensure!(!token.is_empty(), "请先登录底盘");
        Ok(req.bearer_auth(token))
    }

    fn request(&self, path: &str, params: Value) -> Result<reqwest::RequestBuilder> {
        self.authorized(
            self.http
                .get(format!("http://{HOST}/api/{path}"))
                .query(&params),
        )
    }

    async fn get(&self, path: &str, params: Value) -> Result<Value> {
        let reply = self
            .request(path, params)?
            .send()
            .await?
            .error_for_status()?;
        data(reply.json().await?)
    }

    fn map_task(&self, op: &str, p: &Value, work: &Value) -> Result<Value> {
        ensure!(work.is_object(), "等待底盘工作状态");
        let (path, params, done) = match op {
            "map_start" => {
                ensure!(!mapping(work), "底盘正在建图");
                ensure!(
                    !matches!(work["robotNavActionStatus"].as_i64(), Some(2 | 4 | 5)),
                    "请先停止导航任务"
                );
                let name = p["map"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .context("请填写新地图名称")?;
                (
                    "map/create/start",
                    json!({"mapName":name,"bagRecord":p["bag"] == true}),
                    "建图已启动",
                )
            }
            "map_save" => {
                ensure!(mapping(work), "底盘未在建图");
                (
                    "map/create/save/stop",
                    json!({"remark":p["remark"].as_str().unwrap_or("")}),
                    "地图已保存",
                )
            }
            "map_discard" => {
                ensure!(mapping(work), "底盘未在建图");
                ("map/create/stop", json!({}), "已放弃本次建图")
            }
            _ => bail!("未知建图命令"),
        };
        self.begin_map_request(op, self.request(path, params)?, done)
    }

    // 启动可能超过两分钟，不能让串行 RPC 队列里的控制续租等待底盘。
    fn begin_map_request(
        &self,
        op: &str,
        req: reqwest::RequestBuilder,
        done: &'static str,
    ) -> Result<Value> {
        let req = req.timeout(Duration::from_secs(150));
        let progress = self.mapping.clone();
        let work = self.work.clone();
        *progress.lock().unwrap() = Mapping {
            operation: op.into(),
            pending: op.into(),
            message: String::new(),
            success: false,
        };
        *self.image.lock().unwrap() = None;
        tokio::spawn(async move {
            let result = async { data(req.send().await?.error_for_status()?.json().await?) }.await;
            let mut state = progress.lock().unwrap();
            // 后续指令只依据应答之后上报的工作状态，尤其不能把超时视为已停止。
            *work.lock().unwrap() = None;
            state.pending.clear();
            state.success = result.is_ok();
            state.message = match result {
                Ok(_) => done.into(),
                Err(err) => format!("地图操作未确认：{err}"),
            };
        });
        Ok(json!({"pending":op}))
    }

    pub async fn query(&self, params: Value) -> Result<Value> {
        let map = json!({"mapName":params["map"]});
        match params["op"].as_str().unwrap_or("") {
            "login" | "login_default" => {
                let credentials = if params["op"] == "login_default" {
                    if !self.token.lock().unwrap().is_empty() {
                        return Ok(Value::Null);
                    }
                    let missing = "车端未配置默认密码，请手动登录";
                    let dir = std::env::var_os("CREDENTIALS_DIRECTORY").context(missing)?;
                    let password = std::fs::read_to_string(
                        std::path::PathBuf::from(dir).join("navigation-password"),
                    )
                    .context(missing)?;
                    let password = password.trim_end();
                    ensure!(!password.is_empty(), missing);
                    json!({"username":"admin","password":password})
                } else {
                    json!({"username":params["username"],"password":params["password"]})
                };
                let result = self
                    .http
                    .post(format!("http://{HOST}/admin/login"))
                    .json(&credentials)
                    .send()
                    .await
                    .map_err(|err| {
                        if err.is_timeout() {
                            anyhow::anyhow!("底盘登录超时，请检查 eth0 网线、专线地址和导航服务")
                        } else if err.is_connect() {
                            anyhow::anyhow!("无法连接底盘 {HOST}:80，请检查 eth0 专线和导航服务")
                        } else {
                            anyhow::anyhow!("底盘登录请求失败：{err}")
                        }
                    })?
                    .error_for_status()?
                    .json()
                    .await
                    .context("底盘登录响应不是 JSON，请核对导航服务地址")?;
                let auth = data(result)?;
                let token = auth["accessToken"].as_str().context("底盘未返回登录令牌")?;
                ensure!(!token.is_empty(), "底盘返回了空令牌");
                *self.token.lock().unwrap() = token.into();
                Ok(Value::Null)
            }
            "walls" => self.get("vm/get/by/mapname", map).await,
            "laser" => {
                *self.last_laser_query.lock().unwrap() = Some(Instant::now());
                Ok(
                    json!({"front":sample(&self.lasers[0],3), "back":sample(&self.lasers[1],3),
                    "camera":sample(&self.lasers[2],3)}),
                )
            }
            "export" => self.export(map).await,
            "upload" => {
                ensure!(!self.token.lock().unwrap().is_empty(), "请先登录底盘");
                self.upload.lock().unwrap().append(&params)
            }
            "maps" => self.get("map/get/all", json!({})).await,
            "points" => self.get("point/get/by/mapname", map).await,
            "routes" => self.get("route/get/by/mapname", map).await,
            "roads" => self.get("road_net/get/by/mapname", map).await,
            "image" => self.get("map/get/png", map).await,
            "live_image" => Ok(sample(&self.image, 3)["data"].take()),
            _ => bail!("未知导航查询"),
        }
    }

    pub async fn stop(&self) -> Result<Value> {
        let result = self.get("nav/task/stop", json!({})).await?;
        self.active.store(false, Ordering::SeqCst);
        Ok(result)
    }

    pub async fn cancel(&self) -> Result<()> {
        let _guard = self.gate.lock().await;
        if self.active() {
            self.stop().await?;
        }
        Ok(())
    }

    // 任务启动后只在明确收到停止应答时归还手动驾驶，超时不能视为停车。
    pub async fn task(&self, p: Value) -> Result<Value> {
        let op = p["op"].as_str().unwrap_or("");
        if op == "stop" {
            return self.stop().await;
        }
        ensure!(!self.mapping_pending(), "正在处理建图请求");
        let work = sample(&self.work, 9);
        if op.starts_with("map_") {
            ensure!(!self.active(), "请先停止导航");
            return self.map_task(op, &p, &work);
        }
        ensure!(!mapping(&work), "请先结束建图");
        if op == "pause" {
            return self.get("nav/task/pause", json!({})).await;
        }
        if op == "resume" {
            ensure!(self.active(), "请先下发导航任务");
            return self.get("nav/task/resume", json!({})).await;
        }
        ensure!(!self.active(), "请先停止上一个任务");
        if matches!(
            op,
            "wall_add"
                | "wall_update"
                | "wall_delete"
                | "erase"
                | "clear_cost"
                | "import"
                | "point_save"
                | "point_delete"
                | "route_save"
                | "route_delete"
                | "road_save"
                | "road_delete"
        ) {
            ensure!(
                work.is_object()
                    && !matches!(work["robotNavActionStatus"].as_i64(), Some(2 | 4 | 5)),
                "请确认底盘工作状态并停止导航"
            );
            return self.edit_map(op, &p, &work).await;
        }
        let map = p["map"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("请选择地图")?;
        if op == "switch" {
            return self.get("nav/switch/map", json!({"mapName":map})).await;
        }
        ensure!(work["mapName"] == map, "当前地图不符或工作状态已过期");
        let road = p["road"] == true;
        let (path, query) = match op {
            "route" => {
                let id = p["id"].as_u64().context("请选择路径")?;
                self.check_item("route", map, id).await?;
                ("nav/task/follow/route/id", json!({"id":id, "repeats":1}))
            }
            "trail" => (
                "nav/task/follow/mapping/route",
                json!({"mapName":map,"repeats":1}),
            ),
            "point" => (
                "nav/task/point/id",
                json!({"id":p["id"].as_u64().context("请选择点位")?,"followRoadNet":road}),
            ),
            "goal" | "init" => {
                let x = p["x"].as_u64().context("缺少栅格 X")?;
                let y = p["y"].as_u64().context("缺少栅格 Y")?;
                let angle = p["angle"]
                    .as_f64()
                    .filter(|a| (0.0..360.0).contains(a))
                    .context("航向角范围 0 至 360°")?;
                let mut q = json!({"x":x,"y":y,"angle":angle});
                if op == "init" {
                    return self.get("nav/init/pose", q).await;
                }
                q["followRoadNet"] = json!(road);
                ("nav/task/point", q)
            }
            _ => bail!("未知导航任务"),
        };
        ensure!(sample(&self.pose, 3).is_object(), "未收到实时位姿");
        self.active.store(true, Ordering::SeqCst);
        self.get(path, query).await
    }
}

#[cfg(test)]
#[tokio::test]
async fn navigation_login_goal_and_stop() {
    use axum::{
        Json, Router,
        extract::Query,
        http::HeaderMap,
        routing::{get, post},
    };
    use tokio::net::TcpListener;

    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = reqwest::Proxy::http(format!("http://{}", server.local_addr().unwrap())).unwrap();
    let router = Router::new()
        .route(
            "/admin/login",
            post(|| async { Json(json!({"status":true, "data":{"accessToken":"test"}})) }),
        )
        .route(
            "/api/nav/task/point",
            get(
                |headers: HeaderMap, Query(query): Query<Value>| async move {
                    assert_eq!(headers["authorization"], "Bearer test");
                    assert_eq!(
                        query,
                        json!({"angle":"90.0", "x":"30", "y":"50","followRoadNet":"true"})
                    );
                    Json(json!({"status":true}))
                },
            ),
        )
        .route(
            "/api/map/create/start",
            get(|Query(q): Query<Value>| async move {
                assert_eq!(q, json!({"mapName":"一楼","bagRecord":"true"}));
                Json(json!({"status":true}))
            }),
        )
        .route(
            "/api/map/create/save/stop",
            get(|Query(q): Query<Value>| async move {
                assert_eq!(q["remark"], "测试");
                Json(json!({"status":true}))
            }),
        )
        .route(
            "/api/map/create/stop",
            get(|| async { Json(json!({"status":true})) }),
        )
        .route(
            "/api/nav/task/follow/mapping/route",
            get(|Query(q): Query<Value>| async move {
                assert_eq!(q, json!({"mapName":"展厅","repeats":"1"}));
                Json(json!({"status":true}))
            }),
        )
        .route(
            "/api/nav/task/stop",
            get(|| async { Json(json!({"status":true})) }),
        );
    let task = tokio::spawn(async move { axum::serve(server, router).await.unwrap() });
    let nav = Navigation {
        http: Client::builder().proxy(proxy).build().unwrap(),
        ..Default::default()
    };
    nav.query(json!({"op":"login","username":"user","password":"test"}))
        .await
        .unwrap();
    let goal = json!({"op":"goal","map":"展厅","x":30,"y":50,"angle":90,"road":true});
    assert!(nav.task(goal.clone()).await.is_err());
    *nav.work.lock().unwrap() = Some((Instant::now(), json!({"mapName":"展厅"})));
    *nav.pose.lock().unwrap() =
        Some((Instant::now(), json!({"position":{"x":10,"y":5},"angle":0})));
    nav.task(goal).await.unwrap();
    assert!(nav.active());
    nav.cancel().await.unwrap();
    assert!(!nav.active());
    nav.task(json!({"op":"trail","map":"展厅"})).await.unwrap();
    let start = json!({"op":"map_start","map":"一楼","bag":true});
    assert!(nav.task(start.clone()).await.is_err());
    nav.cancel().await.unwrap();

    async fn complete(nav: &Navigation, msg: &str) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while nav.mapping_pending() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(nav.snapshot()["mapping"]["message"], msg);
        assert!(nav.snapshot()["work"].is_null());
    }

    nav.task(start.clone()).await.unwrap();
    assert!(nav.task(start.clone()).await.is_err());
    complete(&nav, "建图已启动").await;
    let scanning = || Some((Instant::now(), json!({"robotMapStatus":2})));
    *nav.work.lock().unwrap() = scanning();
    *nav.image.lock().unwrap() = Some((Instant::now(), json!({"data":"cG5n"})));
    assert_eq!(nav.query(json!({"op":"live_image"})).await.unwrap(), "cG5n");
    assert!(nav.task(start).await.is_err());
    assert!(nav.task(json!({"op":"switch","map":"展厅"})).await.is_err());
    nav.task(json!({"op":"map_save","remark":"测试"}))
        .await
        .unwrap();
    complete(&nav, "地图已保存").await;
    assert!(
        nav.query(json!({"op":"live_image"}))
            .await
            .unwrap()
            .is_null()
    );
    *nav.work.lock().unwrap() = scanning();
    nav.task(json!({"op":"map_discard"})).await.unwrap();
    complete(&nav, "已放弃本次建图").await;
    task.abort();
}
