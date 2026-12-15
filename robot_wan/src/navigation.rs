//! 松灵智导：固定连接车内网口；会话只保留登录令牌。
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
    pending: String,
    message: String,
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
    active: AtomicBool,
    pub gate: tokio::sync::Mutex<()>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            http: Client::builder()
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
               "mapping":*self.mapping.lock().unwrap(),
               "pose":sample(&self.pose,3),"work":sample(&self.work,9)})
    }

    async fn feed(&self, uri: &str, slot: &Sample) {
        loop {
            if (uri != "real_time_map_png" || mapping(&sample(&self.work, 9)))
                && !self.token.lock().unwrap().is_empty()
                && let Ok((mut ws, _)) = connect_async(format!("ws://{HOST}:6060/{uri}")).await
            {
                while let Ok(Some(Ok(frame))) =
                    tokio::time::timeout(Duration::from_secs(10), ws.next()).await
                {
                    if frame.is_close() {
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
            self.feed("real_time_map_png", &self.image)
        );
    }

    fn request(&self, path: &str, params: Value) -> Result<reqwest::RequestBuilder> {
        let token = self.token.lock().unwrap().clone();
        ensure!(!token.is_empty(), "请先登录底盘");
        Ok(self
            .http
            .get(format!("http://{HOST}/api/{path}"))
            .bearer_auth(token)
            .query(&params))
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
        // 启动可能超过两分钟，不能让串行 RPC 队列里的控制续租等待底盘。
        let req = self
            .request(path, params)?
            .timeout(Duration::from_secs(150));
        let progress = self.mapping.clone();
        let work = self.work.clone();
        *progress.lock().unwrap() = Mapping {
            pending: op.into(),
            message: String::new(),
        };
        *self.image.lock().unwrap() = None;
        tokio::spawn(async move {
            let result = async { data(req.send().await?.error_for_status()?.json().await?) }.await;
            let mut state = progress.lock().unwrap();
            // 后续指令只依据应答之后上报的工作状态，尤其不能把超时视为已停止。
            *work.lock().unwrap() = None;
            state.pending.clear();
            state.message = match result {
                Ok(_) => done.into(),
                Err(err) => format!("建图操作未确认：{err}"),
            };
        });
        Ok(json!({"pending":op}))
    }

    pub async fn query(&self, params: Value) -> Result<Value> {
        let map = json!({"mapName":params["map"]});
        match params["op"].as_str().unwrap_or("") {
            "login" => {
                let result = self
                    .http
                    .post(format!("http://{HOST}/admin/login"))
                    .json(&json!({"username":params["username"],"password":params["password"]}))
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                let auth = data(result)?;
                let token = auth["accessToken"].as_str().context("底盘未返回登录令牌")?;
                *self.token.lock().unwrap() = token.into();
                Ok(Value::Null)
            }
            "maps" => self.get("map/get/all", json!({})).await,
            "points" => self.get("point/get/by/mapname", map).await,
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
