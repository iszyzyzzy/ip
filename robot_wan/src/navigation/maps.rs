use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{header, multipart};

const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Upload {
    id: String,
    bytes: Vec<u8>,
}

impl Upload {
    pub(super) fn append(&mut self, p: &Value) -> Result<Value> {
        let id = p["id"]
            .as_str()
            .filter(|v| !v.is_empty())
            .context("缺少传输编号")?;
        let offset = p["offset"].as_u64().context("缺少分片位置")? as usize;
        let part = STANDARD.decode(p["chunk"].as_str().context("缺少地图分片")?)?;
        if offset == 0 {
            self.id = id.into();
            self.bytes.clear();
        }
        ensure!(
            id == self.id && offset == self.bytes.len(),
            "地图分片顺序错误，请重新导入"
        );
        ensure!(offset + part.len() <= LIMIT, "地图包超过 32 MiB");
        self.bytes.extend_from_slice(&part);
        Ok(json!(self.bytes.len()))
    }

    fn finish(&mut self, p: &Value) -> Result<multipart::Form> {
        ensure!(
            self.id == p["id"] && !self.bytes.is_empty() && p["size"] == self.bytes.len(),
            "地图包不完整"
        );
        let name = p["name"]
            .as_str()
            .filter(|s| valid_filename(s))
            .context("无效的地图包名称")?;
        let file = multipart::Part::bytes(std::mem::take(&mut self.bytes))
            .file_name(name.to_owned())
            .mime_str("application/octet-stream")?;
        Ok(multipart::Form::new().part("file", file))
    }
}

fn valid_filename(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}

fn file_name(disposition: &str) -> Option<String> {
    let parts = disposition.split(';').map(str::trim);
    let encoded = parts
        .clone()
        .find_map(|s| s.strip_prefix("filename*="))
        .and_then(|s| s.split_once("''"))
        .and_then(|(_, s)| percent_encoding::percent_decode_str(s).decode_utf8().ok());
    encoded
        .map(|s| s.into_owned())
        .or_else(|| {
            parts
                .into_iter()
                .find_map(|s| s.strip_prefix("filename="))
                .map(|s| s.trim_matches('"').to_owned())
        })
        .filter(|s| valid_filename(s))
}

impl Navigation {
    pub(super) async fn export(&self, map: Value) -> Result<Value> {
        let mut response = self
            .request("map/export", map)?
            .timeout(Duration::from_secs(30))
            .send()
            .await?
            .error_for_status()?;
        let headers = response.headers();
        let name = headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(file_name);
        let kind = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        ensure!(!kind.contains("text/html"), "底盘未返回地图包，请重新登录");
        if kind.contains("application/json") && name.is_none() {
            data(response.json().await?)?;
            bail!("底盘未返回地图包");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= LIMIT, "地图包超过 32 MiB");
            bytes.extend_from_slice(&chunk);
        }
        ensure!(!bytes.is_empty(), "底盘返回空文件");
        Ok(json!({"name":name, "base64":STANDARD.encode(bytes)}))
    }

    fn post(&self, path: &str) -> Result<reqwest::RequestBuilder> {
        self.authorized(self.http.post(format!("http://{HOST}/api/{path}")))
    }

    pub(super) async fn check_item(&self, kind: &str, map: &str, id: u64) -> Result<()> {
        let rows = self
            .get(&format!("{kind}/get/by/mapname"), json!({"mapName":map}))
            .await?;
        ensure!(
            rows.as_array()
                .is_some_and(|rows| rows.iter().any(|w| w["id"] == id)),
            "该地图上没有此记录，请刷新"
        );
        Ok(())
    }

    pub(super) async fn edit_map(&self, op: &str, p: &Value, work: &Value) -> Result<Value> {
        if op == "import" {
            let form = self.upload.lock().unwrap().finish(p)?;
            return self.begin_map_request(
                op,
                self.post("map/import")?.multipart(form),
                "地图已导入",
            );
        }
        let map = p["map"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("请选择地图")?;
        if op == "clear_cost" {
            ensure!(work["mapName"] == map, "仅可清除当前地图的代价层");
            return self.get("map/clear/costmap", json!({})).await;
        }
        // 删除、更新和按 ID 巡航的底盘接口不带 mapName，先核对归属。
        let kind = match op.split('_').next().unwrap_or_default() {
            "point" => "point",
            "route" => "route",
            "road" => "road_net",
            "wall" => "vm",
            _ => "",
        };
        let update = !p["id"].is_null();
        if !kind.is_empty() && (update || op.ends_with("_delete") || op == "wall_update") {
            let id = p["id"].as_u64().context("缺少记录 ID")?;
            self.check_item(kind, map, id).await?;
            if op.ends_with("_delete") {
                return self.get(&format!("{kind}/delete"), json!({"id":id})).await;
            }
        }
        if op.ends_with("_save") {
            let mut body = match kind {
                "point" => {
                    ensure!(
                        p["x"].is_u64()
                            && p["y"].is_u64()
                            && p["angle"]
                                .as_f64()
                                .is_some_and(|a| (0.0..360.0).contains(&a)),
                        "点位坐标或朝向无效"
                    );
                    json!({"pointName":p["pointName"], "pointSn":p["pointSn"], "x":p["x"],
                        "y":p["y"], "angle":p["angle"], "type":p["type"]})
                }
                "route" => {
                    ensure!(
                        p["points"]
                            .as_array()
                            .is_some_and(|v| v.len() >= 2 && v.iter().all(Value::is_string)),
                        "路径至少需要两个点位"
                    );
                    json!({"pathName":p["pathName"], "pathSn":p["pathSn"], "points":p["points"]})
                }
                "road_net" => {
                    ensure!(
                        p["graph"].as_object().is_some_and(|g| !g.is_empty()),
                        "路网不能为空"
                    );
                    json!({"graph":p["graph"].to_string()})
                }
                _ => bail!("未知地图记录"),
            };
            let action = if update {
                body["id"] = p["id"].clone();
                "update"
            } else {
                body["mapName"] = json!(map);
                "add"
            };
            body["remark"] = json!(p["remark"].as_str().unwrap_or(""));
            return data(
                self.post(&format!("{kind}/{action}"))?
                    .json(&body)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?,
            );
        }
        let points: Vec<[u32; 2]> = serde_json::from_value(p["points"].clone())?;
        let closed = op == "erase" || p["closed"] == true;
        ensure!(points.len() >= if closed { 3 } else { 2 }, "顶点不足");
        let (path, body) = if op == "erase" {
            ("map/erase", json!({"mapName":map, "polygon":points}))
        } else {
            let mut vertices = points;
            if closed {
                vertices.push(vertices[0]);
            }
            // 虚拟墙 data 是 JSON 字符串，擦除区域 polygon 则直接传坐标数组。
            let mut body = json!({"data":serde_json::to_string(&vertices)?, "remark":p["remark"].as_str().unwrap_or("")});
            if op == "wall_update" {
                body["id"] = p["id"].clone();
                ("vm/update", body)
            } else {
                body["mapName"] = json!(map);
                body["type"] = json!(if closed { "2" } else { "1" });
                ("vm/add", body)
            }
        };
        data(
            self.post(path)?
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?,
        )
    }
}

#[cfg(test)]
#[tokio::test]
async fn map_operations_and_archive() {
    use axum::{
        Json, Router,
        body::Bytes,
        http::HeaderMap,
        routing::{get, post},
    };
    use tokio::net::TcpListener;
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = reqwest::Proxy::http(format!("http://{}", server.local_addr().unwrap())).unwrap();
    let app = Router::new()
        .route("/api/point/add", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["pointSn"], "A");
            assert_eq!(body["mapName"], "大厅");
            Json(json!({"status":true}))
        }))
        .route("/api/route/get/by/mapname", get(|| async {Json(json!({"status":true,"data":[{"id":7}]}))}))
        .route("/api/route/update", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["id"],7);
            assert_eq!(body["points"],json!(["A","B"]));
            Json(json!({"status":true}))
        }))
        .route("/api/road_net/add", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["graph"],r#"{"A":{"B":5}}"#);
            Json(json!({"status":true}))
        }))
        .route("/api/nav/task/follow/route/id", get(|| async {Json(json!({"status":true}))}))
        .route("/api/nav/task/stop", get(|| async {Json(json!({"status":true}))}))
        .route("/api/map/export", get(|| async {
            ([(header::CONTENT_DISPOSITION, "attachment; filename*=UTF-8''%E5%9C%B0%E5%9B%BE.zip")], [0u8, 255, 1, 2].to_vec())
        }))
        .route("/api/map/import", post(|headers: HeaderMap, body: Bytes| async move {
            assert!(headers["content-type"].to_str().unwrap().starts_with("multipart/form-data;"));
            assert!(String::from_utf8_lossy(&body).contains("name=\"file\""));
            assert!(body.windows(4).any(|v| v == [0,255,1,2]));
            Json(json!({"status":true}))
        }))
        .route("/api/vm/get/by/mapname", get(|| async {Json(json!({"status":true,"data":[{"id":3}]}))}))
        .route("/api/vm/add", post(|Json(body): Json<Value>| async move {
            assert_eq!(body, json!({"type":"2","mapName":"大厅","remark":"设备","data":"[[1,2],[3,4],[4,2],[1,2]]"}));
            Json(json!({"status":true}))
        }))
        .route("/api/vm/update", post(|Json(body): Json<Value>| async move {
            assert_eq!(body, json!({"id":3,"remark":"入口","data":"[[1,2],[3,4]]"}));
            Json(json!({"status":true}))
        }))
        .route("/api/vm/delete", get(|| async {Json(json!({"status":true}))}))
        .route("/api/map/erase", post(|Json(body): Json<Value>| async move {
            assert_eq!(body["polygon"],json!([[1,2],[3,4],[4,2]]));
            Json(json!({"status":true}))
        }))
        .route("/api/map/clear/costmap", get(|| async {Json(json!({"status":true}))}));
    let task = tokio::spawn(async move { axum::serve(server, app).await.unwrap() });
    let nav = Navigation {
        http: Client::builder().proxy(proxy).build().unwrap(),
        ..Default::default()
    };
    *nav.token.lock().unwrap() = "test".into();
    *nav.work.lock().unwrap() = Some((Instant::now(), json!({"mapName":"大厅"})));
    nav.task(json!({"op":"point_save","map":"大厅","pointSn":"A","pointName":"接待","type":"0","x":12,"y":34,"angle":90})).await.unwrap();
    nav.task(json!({"op":"route_save","id":7,"map":"大厅","pathSn":"R","pathName":"迎宾","points":["A","B"]})).await.unwrap();
    nav.task(json!({"op":"road_save","map":"大厅","graph":{"A":{"B":5}}}))
        .await
        .unwrap();
    *nav.pose.lock().unwrap() = Some((Instant::now(), json!({"angle":0})));
    nav.task(json!({"op":"route","id":7,"map":"大厅"}))
        .await
        .unwrap();
    assert!(nav.active());
    nav.cancel().await.unwrap();
    let add = json!({"op":"wall_add","map":"大厅","closed":true,"remark":"设备","points":[[1,2],[3,4],[4,2]]});
    nav.task(add).await.unwrap();
    nav.task(
        json!({"op":"wall_update","id":3,"map":"大厅","points":[[1,2],[3,4]],"remark":"入口"}),
    )
    .await
    .unwrap();
    assert!(
        nav.task(json!({"op":"wall_delete","id":4,"map":"大厅"}))
            .await
            .is_err()
    );
    nav.task(json!({"op":"wall_delete","id":3,"map":"大厅"}))
        .await
        .unwrap();
    assert!(
        nav.task(json!({"op":"erase","map":"大厅","points":[[1,2],[3,4]]}))
            .await
            .is_err()
    );
    nav.task(json!({"op":"erase","map":"大厅","points":[[1,2],[3,4],[4,2]]}))
        .await
        .unwrap();
    assert!(
        nav.task(json!({"op":"clear_cost","map":"旧地图"}))
            .await
            .is_err()
    );
    nav.task(json!({"op":"clear_cost","map":"大厅"}))
        .await
        .unwrap();
    let mut chassis = json!({"mode":{"mode":3,"switching":false},"feedback_age_ms":{"mode":1,"motion":25},"motion":{"speed_m_s":0,"yaw_rate_rad_s":0}});
    assert!(parked(&chassis));
    chassis["feedback_age_ms"]["motion"] = json!(350);
    assert!(!parked(&chassis));
    *nav.lasers[0].lock().unwrap() = Some((Instant::now(), json!([[4, 5]])));
    let clouds = nav.query(json!({"op":"laser"})).await.unwrap();
    assert_eq!(clouds["front"], json!([[4, 5]]));
    assert!(clouds["back"].is_null());
    let archive = nav
        .query(json!({"op":"export","map":"大厅"}))
        .await
        .unwrap();
    assert_eq!(archive, json!({"name":"地图.zip","base64":"AP8BAg=="}));
    let upload = |offset: usize, chunk: &str| {
        nav.query(json!({"op":"upload","offset":offset,"id":"u","chunk":chunk}))
    };
    upload(0, "AP8B").await.unwrap();
    assert!(upload(4, "Ag==").await.is_err());
    upload(3, "Ag==").await.unwrap();
    nav.task(json!({"op":"import","size":4,"id":"u","name":"地图.zip"}))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while nav.mapping_pending() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(nav.snapshot()["mapping"]["message"], "地图已导入");
    task.abort();
}
