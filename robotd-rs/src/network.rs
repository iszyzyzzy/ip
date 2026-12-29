use crate::pb;
use std::{
    sync::{Arc, Mutex, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, task::JoinHandle};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(3);

/// 后台低频采集车端网络信号状态，避免阻塞 5ms/20ms 实时运动控制线程。
#[derive(Clone)]
pub struct NetworkMonitor {
    simulated: bool,
    status: Arc<RwLock<pb::NetworkStatus>>,
    stop: watch::Sender<bool>,
    task: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl NetworkMonitor {
    pub fn start(simulated: bool, rt: &tokio::runtime::Handle) -> Self {
        let initial = if simulated {
            simulated_status()
        } else {
            pb::NetworkStatus {
                kind: "unknown".into(),
                updated_at_ms: now_ms(),
                ..Default::default()
            }
        };
        let status = Arc::new(RwLock::new(initial));
        let (stop, mut stop_rx) = watch::channel(false);
        let task = if simulated {
            None
        } else {
            let shared = status.clone();
            Some(rt.spawn(async move {
                loop {
                    if let Ok(sampled) = tokio::task::spawn_blocking(probe_system_network).await {
                        *shared.write().unwrap() = sampled;
                    }
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        _ = tokio::time::sleep(SAMPLE_INTERVAL) => {}
                    }
                }
            }))
        };
        Self {
            simulated,
            status,
            stop,
            task: Arc::new(Mutex::new(task)),
        }
    }

    pub fn status(&self) -> pb::NetworkStatus {
        let mut s = self.status.read().unwrap().clone();
        if self.simulated {
            s.updated_at_ms = now_ms();
        }
        s
    }

    pub async fn shutdown(&self) {
        self.stop.send_replace(true);
        let handle = self.task.lock().unwrap().take();
        if let Some(h) = handle {
            let _ = h.await;
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn simulated_status() -> pb::NetworkStatus {
    pb::NetworkStatus {
        kind: "wifi".into(),
        interface: "sim0".into(),
        connected: true,
        signal_percent: Some(85),
        rssi_dbm: Some(-55),
        ssid: "sim-wifi".into(),
        operator: String::new(),
        technology: "simulated".into(),
        updated_at_ms: now_ms(),
        error: String::new(),
    }
}

/// 将典型 RSSI（-100 dBm ~ -50 dBm）线性归一化到 0..=100。
pub fn rssi_to_percent(rssi_dbm: i32) -> i32 {
    ((rssi_dbm + 100) * 2).clamp(0, 100)
}

/// 解析 Linux `/proc/net/route`，选取 Metric 最小的默认出网网卡。
pub fn parse_default_route(content: &str) -> Option<String> {
    let mut best: Option<(u32, String)> = None;
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 8 {
            continue;
        }
        if cols[1] != "00000000" {
            continue;
        }
        let Ok(flags) = u32::from_str_radix(cols[3], 16) else {
            continue;
        };
        // RTF_UP (0x1) | RTF_GATEWAY (0x2)
        if flags & 0x3 != 0x3 {
            continue;
        }
        let metric = cols[6].parse::<u32>().unwrap_or(u32::MAX);
        if best.as_ref().is_none_or(|(m, _)| metric < *m) {
            best = Some((metric, cols[0].to_string()));
        }
    }
    best.map(|(_, iface)| iface)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct WifiExtra {
    pub ssid: String,
    pub signal_percent: Option<i32>,
    pub rssi_dbm: Option<i32>,
    pub technology: String,
}

fn freq_to_band(mhz: f64) -> &'static str {
    if mhz >= 5925.0 {
        "Wi-Fi 6GHz"
    } else if mhz >= 4900.0 {
        "Wi-Fi 5GHz"
    } else if mhz >= 2400.0 {
        "Wi-Fi 2.4GHz"
    } else {
        "Wi-Fi"
    }
}

/// 解析 Linux `/proc/net/wireless`，返回指定网卡的 `(signal_percent, rssi_dbm)`。
pub fn parse_proc_wireless(content: &str, iface: &str) -> Option<(Option<i32>, Option<i32>)> {
    for line in content.lines().skip(2) {
        let (dev, rest) = line.split_once(':')?;
        if dev.trim() != iface {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 3 {
            return None;
        }
        let link = cols[1].trim_end_matches('.').parse::<i32>().ok();
        let level = cols[2].trim_end_matches('.').parse::<i32>().ok();
        if let Some(lv) = level {
            if lv < 0 {
                return Some((Some(rssi_to_percent(lv)), Some(lv)));
            }
            // 部分无线驱动将 level 报告为 0..100 正整数。
            if (0..=100).contains(&lv) {
                return Some((Some(lv), None));
            }
        }
        if let Some(q) = link {
            let pct = if q <= 70 {
                (q * 100 / 70).clamp(0, 100)
            } else {
                q.clamp(0, 100)
            };
            return Some((Some(pct), None));
        }
        return Some((None, None));
    }
    None
}

/// 解析 `iw dev <iface> link` 输出，获取 SSID、频段与精确 dBm。
pub fn parse_iw_link(content: &str) -> Option<WifiExtra> {
    if content.contains("Not connected") || content.trim().is_empty() {
        return None;
    }
    let mut info = WifiExtra::default();
    for line in content.lines() {
        let t = line.trim();
        if let Some(ssid) = t.strip_prefix("SSID:") {
            info.ssid = ssid.trim().to_string();
        } else if let Some(freq) = t.strip_prefix("freq:") {
            if let Some(mhz) = freq
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
            {
                info.technology = freq_to_band(mhz).into();
            }
        } else if let Some(sig) = t.strip_prefix("signal:")
            && let Some(dbm) = sig
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
        {
            let rssi = dbm.round() as i32;
            info.rssi_dbm = Some(rssi);
            info.signal_percent = Some(rssi_to_percent(rssi));
        }
    }
    if info.ssid.is_empty() && info.rssi_dbm.is_none() && info.technology.is_empty() {
        return None;
    }
    Some(info)
}

/// 按未转义的 `:` 切分 `nmcli -t` 行，避免 SSID 内含 `\:` 被误切。
fn split_nmcli_escaped(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                cur.push(next);
            }
        } else if c == ':' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

/// 解析 `nmcli -t -f ACTIVE,SSID,SIGNAL,FREQ dev wifi list ifname <iface>` 输出。
pub fn parse_nmcli_wifi(content: &str) -> Option<WifiExtra> {
    for line in content.lines() {
        let cols = split_nmcli_escaped(line.trim());
        if cols.len() < 4 || cols[0] != "yes" {
            continue;
        }
        let signal_percent = cols[2].trim().parse::<i32>().ok().map(|v| v.clamp(0, 100));
        let technology = cols[3]
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mhz| freq_to_band(mhz).to_string())
            .unwrap_or_default();
        return Some(WifiExtra {
            ssid: cols[1].clone(),
            signal_percent,
            rssi_dbm: None,
            technology,
        });
    }
    None
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CellularInfo {
    pub connected: bool,
    pub signal_percent: Option<i32>,
    pub operator: String,
    pub technology: String,
    pub net_ports: Vec<String>,
}

fn parse_json_i32(v: &serde_json::Value) -> Option<i32> {
    if let Some(n) = v.as_i64() {
        return Some(n as i32);
    }
    if let Some(f) = v.as_f64() {
        return Some(f.round() as i32);
    }
    let s = v.as_str()?.trim();
    if s.is_empty() || s == "--" {
        return None;
    }
    s.parse::<f64>().ok().map(|f| f.round() as i32)
}

fn format_access_tech(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "5gnr" => "5G".into(),
        "lte" => "LTE".into(),
        "umts" | "hsdpa" | "hsupa" | "hspa" | "hspa-plus" => "3G".into(),
        "gsm" | "gprs" | "edge" => "2G".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// 解析 `mmcli -m any --output-json` 输出。
pub fn parse_mmcli_modem(json_text: &str) -> Option<CellularInfo> {
    let root: serde_json::Value = serde_json::from_str(json_text).ok()?;
    let modem = root.get("modem")?;
    let generic = modem.get("generic")?;
    let state = generic
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let connected = matches!(state, "connected" | "registered");
    let signal_percent = generic
        .pointer("/signal-quality/value")
        .and_then(parse_json_i32)
        .map(|v| v.clamp(0, 100));
    let technology = generic
        .get("access-technologies")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find_map(|v| v.as_str()))
        .filter(|s| !s.is_empty() && *s != "unknown")
        .map(format_access_tech)
        .unwrap_or_default();
    let operator = modem
        .pointer("/3gpp/operator-name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "--")
        .unwrap_or_default()
        .to_string();
    let mut net_ports = Vec::new();
    if let Some(ports) = generic.get("ports").and_then(|v| v.as_array()) {
        for p in ports.iter().filter_map(|v| v.as_str()) {
            if let Some(name) = p.strip_suffix("(net)").map(str::trim)
                && !name.is_empty()
            {
                net_ports.push(name.to_string());
            }
        }
    }
    Some(CellularInfo {
        connected,
        signal_percent,
        operator,
        technology,
        net_ports,
    })
}

/// 解析 `mmcli -m any --signal-get --output-json` 输出，按 5G > LTE > 3G > 2G 优先取 dBm。
pub fn parse_mmcli_signal_dbm(json_text: &str) -> Option<i32> {
    let root: serde_json::Value = serde_json::from_str(json_text).ok()?;
    for ptr in [
        "/modem/signal/5g/rsrp",
        "/modem/signal/lte/rsrp",
        "/modem/signal/lte/rssi",
        "/modem/signal/umts/rssi",
        "/modem/signal/gsm/rssi",
    ] {
        if let Some(v) = root.pointer(ptr).and_then(parse_json_i32) {
            return Some(v);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn run_cmd_timeout(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let out = child.wait_with_output().ok()?;
                return String::from_utf8(out.stdout).ok();
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(target_os = "linux")]
fn is_wifi_iface(iface: &str, proc_wireless: Option<&str>) -> bool {
    if std::path::Path::new(&format!("/sys/class/net/{iface}/wireless")).exists() {
        return true;
    }
    proc_wireless.is_some_and(|raw| parse_proc_wireless(raw, iface).is_some())
}

#[cfg(target_os = "linux")]
fn is_cellular_iface_name(iface: &str) -> bool {
    ["wwan", "wwp", "ppp", "rmnet", "usb", "enx"]
        .iter()
        .any(|p| iface.starts_with(p))
}

#[cfg(target_os = "linux")]
fn probe_system_network() -> pb::NetworkStatus {
    let ts = now_ms();
    let route_raw = match std::fs::read_to_string("/proc/net/route") {
        Ok(s) => s,
        Err(e) => {
            return pb::NetworkStatus {
                kind: "unknown".into(),
                updated_at_ms: ts,
                error: format!("读取默认路由失败：{e}"),
                ..Default::default()
            };
        }
    };
    let Some(iface) = parse_default_route(&route_raw) else {
        return pb::NetworkStatus {
            kind: "offline".into(),
            connected: false,
            updated_at_ms: ts,
            ..Default::default()
        };
    };

    let wireless_raw = std::fs::read_to_string("/proc/net/wireless").ok();
    if is_wifi_iface(&iface, wireless_raw.as_deref()) {
        let (mut pct, mut rssi) = wireless_raw
            .as_deref()
            .and_then(|s| parse_proc_wireless(s, &iface))
            .unwrap_or((None, None));
        let mut ssid = String::new();
        let mut technology = "Wi-Fi".to_string();

        if let Some(iw_out) = run_cmd_timeout("iw", &["dev", &iface, "link"], Duration::from_secs(2))
            && let Some(extra) = parse_iw_link(&iw_out)
        {
            if !extra.ssid.is_empty() {
                ssid = extra.ssid;
            }
            if !extra.technology.is_empty() {
                technology = extra.technology;
            }
            if extra.rssi_dbm.is_some() {
                rssi = extra.rssi_dbm;
            }
            if extra.signal_percent.is_some() {
                pct = extra.signal_percent;
            }
        }
        // iw 不可用或未返回 SSID/信号时回退 nmcli。
        if (ssid.is_empty() || pct.is_none())
            && let Some(nm_out) = run_cmd_timeout(
                "nmcli",
                &[
                    "-t",
                    "-f",
                    "ACTIVE,SSID,SIGNAL,FREQ",
                    "dev",
                    "wifi",
                    "list",
                    "ifname",
                    &iface,
                ],
                Duration::from_secs(2),
            )
            && let Some(extra) = parse_nmcli_wifi(&nm_out)
        {
            if ssid.is_empty() {
                ssid = extra.ssid;
            }
            if pct.is_none() {
                pct = extra.signal_percent;
            }
            if technology == "Wi-Fi" && !extra.technology.is_empty() {
                technology = extra.technology;
            }
        }
        return pb::NetworkStatus {
            kind: "wifi".into(),
            interface: iface,
            connected: true,
            signal_percent: pct,
            rssi_dbm: rssi,
            ssid,
            operator: String::new(),
            technology,
            updated_at_ms: ts,
            error: String::new(),
        };
    }

    // 非 Wi-Fi 默认路由：尝试通过 ModemManager 判断是否 4G/5G 蜂窝链路。
    if let Some(mm_out) =
        run_cmd_timeout("mmcli", &["-m", "any", "--output-json"], Duration::from_secs(2))
        && let Some(cell) = parse_mmcli_modem(&mm_out)
        && (cell.net_ports.iter().any(|p| p == &iface) || is_cellular_iface_name(&iface))
    {
        let rssi_dbm = run_cmd_timeout(
            "mmcli",
            &["-m", "any", "--signal-get", "--output-json"],
            Duration::from_secs(2),
        )
        .and_then(|s| parse_mmcli_signal_dbm(&s));
        return pb::NetworkStatus {
            kind: "cellular".into(),
            interface: iface,
            connected: cell.connected,
            signal_percent: cell.signal_percent,
            rssi_dbm,
            ssid: String::new(),
            operator: cell.operator,
            technology: if cell.technology.is_empty() {
                "4G".into()
            } else {
                cell.technology
            },
            updated_at_ms: ts,
            error: String::new(),
        };
    }

    pb::NetworkStatus {
        kind: "ethernet".into(),
        interface: iface,
        connected: true,
        updated_at_ms: ts,
        ..Default::default()
    }
}

#[cfg(not(target_os = "linux"))]
fn probe_system_network() -> pb::NetworkStatus {
    pb::NetworkStatus {
        kind: "unknown".into(),
        connected: false,
        updated_at_ms: now_ms(),
        error: "非 Linux 实机环境暂不支持系统网络信号采集".into(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_lowest_metric_default_route() {
        let sample = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
eth0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
wlan0\t00000000\t0103A8C0\t0003\t0\t0\t200\t00000000\t0\t0\t0
wwan0\t00000000\t0100640A\t0003\t0\t0\t100\t00000000\t0\t0\t0
wlan0\t0003A8C0\t00000000\t0001\t0\t0\t200\t00FFFFFF\t0\t0\t0
";
        assert_eq!(parse_default_route(sample).as_deref(), Some("wwan0"));
        assert_eq!(
            parse_default_route("Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n"),
            None
        );
    }

    #[test]
    fn parses_wifi_from_proc_iw_and_nmcli() {
        let proc = "\
Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlan0: 0000   58.  -52.  -256        0      0      0      0      0        0
";
        assert_eq!(parse_proc_wireless(proc, "wlan0"), Some((Some(96), Some(-52))));
        assert_eq!(parse_proc_wireless(proc, "wlan1"), None);

        let iw = "\
Connected to aa:bb:cc:dd:ee:ff (on wlan0)
\tSSID: Lab107-5G
\tfreq: 5180.0
\tsignal: -61 dBm
\ttx bitrate: 433.3 MBit/s
";
        assert_eq!(
            parse_iw_link(iw),
            Some(WifiExtra {
                ssid: "Lab107-5G".into(),
                signal_percent: Some(78),
                rssi_dbm: Some(-61),
                technology: "Wi-Fi 5GHz".into(),
            })
        );
        assert_eq!(parse_iw_link("Not connected.\n"), None);

        let nmcli = "\
no:OtherAP:42:2437 MHz
yes:Lab\\:107:84:5200 MHz
";
        assert_eq!(
            parse_nmcli_wifi(nmcli),
            Some(WifiExtra {
                ssid: "Lab:107".into(),
                signal_percent: Some(84),
                rssi_dbm: None,
                technology: "Wi-Fi 5GHz".into(),
            })
        );
    }

    #[test]
    fn parses_cellular_from_mmcli_json() {
        let modem_json = r#"{
            "modem": {
                "generic": {
                    "state": "connected",
                    "access-technologies": ["lte"],
                    "signal-quality": { "value": "74", "recent": "yes" },
                    "ports": ["cdc-wdm0 (qmi)", "wwan0 (net)"]
                },
                "3gpp": {
                    "operator-name": "CHINA MOBILE"
                }
            }
        }"#;
        assert_eq!(
            parse_mmcli_modem(modem_json),
            Some(CellularInfo {
                connected: true,
                signal_percent: Some(74),
                operator: "CHINA MOBILE".into(),
                technology: "LTE".into(),
                net_ports: vec!["wwan0".into()],
            })
        );

        let signal_json = r#"{
            "modem": {
                "signal": {
                    "5g": { "rsrp": "--" },
                    "lte": { "rsrp": "-89.4", "rssi": "-63.0" }
                }
            }
        }"#;
        assert_eq!(parse_mmcli_signal_dbm(signal_json), Some(-89));
    }
}
