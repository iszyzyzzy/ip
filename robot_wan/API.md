# 公网遥控 API v1

电脑 APP 与车端使用 WebRTC。公网信令负责认证、车辆列表和会话协商。ICE 使用候选地址选择直连或 coturn 中继。连接后通过 WebRTC DataChannel 遥控，通过标准 WebRTC RTP 轨道传输音视频。应用层报文在两种路径上相同。

## 公网信令

公网从 `GET /robot/v1/signal` 升级 WebSocket，请求头带 `Authorization: Bearer <token>`。反代将路径改写为信令进程的 `/v1/signal`，供本机开发直接连接。公网入口采用 WSS。操作员与车辆使用各自固定的凭据，首版一个信令实例管理一辆车和一个活动远程会话。未授权的握手返回 HTTP 401。信令进程的 `GET /healthz` 返回 `{"ok":true}`。

每条消息为 UTF-8 JSON 对象。请求可带 `id`，直接响应回显该字段。与会话相关的转发和关闭通知携带 `sid`。信令 WebSocket 断开不关闭已建立的 WebRTC 会话。车端断线重连发送 `robot.hello` 时可附带当前 `sid` 并顶替旧连接；操作员断线重连后，可重新发送 `session.open` 替换旧会话，或凭 `sid` 发送 `session.close` 结束旧会话。

| APP 发送 | 字段 | 接收 |
| --- | --- | --- |
| `robots.list` | 可选 `id` | `robots.list` 的 `robots[]`，元素含 `robot_id`、`online`、`busy`、`capabilities` |
| `session.open` | `robot_id`、`version: 1` | `session.opened` 含 `sid`、`robot_id`、`capabilities` 和 `ice_servers` |
| `offer` | `sid`、`sdp` | 车端发回 `answer`，含 `sid`、`sdp` |
| `ice` | `sid`、`candidate` | 对端可按同格式发消息。车端的本地候选直接放入 answer SDP |
| `session.close` | `sid` | `session.closed` 含 `sid`、`reason` |

`candidate` 为 `{"candidate":"candidate:…","sdpMid":"0","sdpMLineIndex":0}`。候选结束时填 JSON `null`。可直接把收集完毕的候选放到 offer SDP。使用增量候选的 APP 先发 offer。首版每个会话协商一次，切网后需要重新协商时关闭旧会话并打开新会话。

`ice_servers` 为 WebRTC ICE server 对象数组。STUN 项含 `urls`，TURN 项额外含 `username` 和 `credential`。每个实例提供一个 TURN URL。测试网络可不配置 ICE 服务，此时先验证主机候选直连。车辆使用独立凭据发送 `{"type":"robot.hello","robot_id":"car-01","version":1,"capabilities":{"audio":true,"video":true,"mic":true}}`，等待 `robot.ready`；若车端重连时仍持有活动 WebRTC 会话，可附带 `"sid"` 字段恢复信令绑定。`capabilities` 中 `audio` 表示车载喊话播放，`video` 表示相机视频回传，`mic` 表示车载麦克风音频回传。

信令错误形如 `{"type":"error","id":"s1","error":{"code":"BUSY","message":"车辆已有远程会话"}}`。常见错误有 `ROBOT_OFFLINE`、`BUSY`、`INVALID_ARGUMENT`、`NOT_FOUND`。

## WebRTC 协商

主路仍按原格式协商。收到 `state.v1` 的 `dual:true` 后，客户端可在同一 `sid` 下发送备用 `offer`，其 `sdp` 为 `{"id":"本次协商编号","standby":"含候选的 SDP"}`。备用 `answer` 的 `sdp` 回显编号，`standby` 为应答 SDP 或失败时的 `null`，成功时 `device` 指明车端网卡。备用候选不另发 `ice`。

两路各自使用不重传的 `pulse.v1` 探活，客户端发文本 `0:时间戳` 或 `1:时间戳`，车端原样回传字节。1 请求备用图传及遥测，0 或超过两秒未续期即停发。会话内两路共用一套控制租约、指令序号和状态序号；备用链路不单独申请控制。

蜂窝 IPv4 备用路径优先使用会话下发的 UDP TURN，分配和收发均绑定 usb0，不改系统路由。没有可用的 UDP TURN 配置时仅尝试直连。

收到 `session.opened` 后，用其中的 ICE 服务创建 PeerConnection，再创建以下 DataChannel 和媒体轨，然后生成 offer。DataChannel 使用 in-band 协商；下表参数为推荐配置，车端按通道名分发报文，不因单个通道关闭而拆毁整个会话。

| 通道名 | 参数 | 用途 |
| --- | --- | --- |
| `rpc.v1` | `ordered=true`，可靠 | 离散操作、续租和喊话 |
| `drive.v1` | `ordered=false, maxRetransmits=0` | 只有 APP 发实时底盘目标 |
| `arm.v1` | `ordered=false, maxRetransmits=0` | 关节目标流，与底盘独立计序 |
| `ssh.v1` | 有序可靠，按需创建 | 二进制，单次连接到车端 127.0.0.1:22 |
| `state.v1` | `ordered=false, maxRetransmits=0` | 只有车端发状态快照 |
| `stop.v1` | `ordered=true`，可靠 | 独立急停请求和应答 |

APP 音轨在全双工模式下使用 **`sendrecv`**（SDP 须包含 Opus）；若仅听取车端环境音可用 `recvonly`，若仅喊话可用 `sendonly`。开始喊话前保持发送端静音，车端未启用 `--mic` 时会自动降级为仅接收喊话。相机视频使用 **recvonly**，SDP 须包含 VP8。若无需某种媒体，可在 offer 中省略该媒体段。`capabilities` 表示车端配置能力，运行时状态见 `state.v1`。

## 命令与状态

`rpc.v1` 和 `stop.v1` 的请求结构为 `{"id":1,"method":"…","params":{}}`。答复为 `{"type":"reply","id":1,"result":{…}}` 或 `{"type":"reply","id":1,"error":{"code":"…","message":"…"}}`。接口字段采用 protobuf JSON 的 snake_case 名称，`uint64`（如配置 revision）在响应中为字符串。急停通道上仅使用 `{"id":99,"method":"stop","params":{"latch":true}}`，服务端始终锁定停止。

| `method` | 主要 `params` | 结果 |
| --- | --- | --- |
| `get_state` / `get_config` / `list_actions` | `{}` | `RobotState` / `ConfigSnapshot` / `ActionList` |
| `get_ai` / `set_ai` | `{}` / `{epoch,settings:{url,model,prompt,tts,key?,clear_key?}}` | 车端设置，返回 has_key，不回传密钥 |
| `nav_query` | `{op:"login",username,password}`、`{op:"maps"}`、`{op:"image"或"points",map}`、`{op:"live_image"}` | 登录、地图列表、图像、点位或实时建图 PNG |
| `nav_task` | `{epoch,op,map?,id?,x?,y?,angle?,road?}` | switch / init / point / goal / trail / route / pause / resume / stop |
| `nav_task` | `{epoch,op:"map_start",map,bag?}`、`{epoch,op:"map_save",remark?}` 或 `{epoch,op:"map_discard"}` | 异步启动、保存或放弃建图 |
| `list_sounds` | `{}` | 车端预制语音文件名列表 `{"names":[…]}` |
| `sound_file` | op 为 upload、read、rename、delete，name 不含 .wav | 需控制权，单块最多 32 KiB，上传使用固定 upload_id、字节 offset、Base64 data 和 last |
| `speaker` | `{"sound":"问候"}` 播放音库中的 WAV，`{"volume":65}` 调车端扬声器音量 | 返回 AudioStatus。音量为 0～100，作用于当前和后续的音频；robotd 重启时恢复为 100 |
| `acquire` | 可选 `ttl_ms`（默认 5000，范围 200..=15000）、可选 `clear_latch` | `epoch`、`ttl_ms` |
| `renew` | `epoch` | 同接管结果，建议每 1000~1500 ms 显式发送 |
| `release` | `epoch` | 释放控制权，底盘驻车，颈部保持 |
| `targets` | `epoch`、`targets` | 颈部、腰部、手臂、单舵机、眼屏或眨眼目标 |
| `run_action` / `cancel_action` | `epoch`，执行时另带 `name` | 接受执行或取消，完成情况看状态 |
| `zero_neck` | `epoch`、`mask` | 设置颈部运行时零位 |
| `update_config` / `update_eyes` | 对应的 `ConfigUpdate` / `EyesUpdate` | 变更后的配置和 revision |
| `put_action` / `capture_preset` / `delete_action` | 对应的 `ActionUpdate` / `PresetCapture` / `ActionDelete` | 动作记录或确认 |
| `get_gamepad` / `set_gamepad` | 查询为空，设置带 `chord`、`action` | 树莓派本机蓝牙手柄状态和绑定 |
| `talk.begin` / `talk.end` | `{}` | 喊话请求状态，实际结果见状态快照 |

结构体细节见 [robot.proto](../robotd/proto/robot.proto) 和 [现有配置命令](../robot_remote/README.md)。APP 无需处理 robotd 的租约 token。整车配置更新后需要重新接管。离散请求超时后应查询执行状态。

`state.v1` 每约 100 ms 推送一条快照。字段为 `seq`、`epoch`、`state`（或后端不可用的 `error`）、`video`、`mic`、`talk`、`dropped_drive`。APP 只使用最新 `seq`。其中 `state.network` 定期回传车端主出网链路信号强度，包含 `kind`（`wifi` / `cellular` / `ethernet` / `offline` / `unknown`）、`interface`、`connected`、`signal_percent`（0..100，未知时省略）、`rssi_dbm`（dBm，未知时省略）、`ssid`、`operator`、`technology`、`updated_at_ms` 与 `error`。WebRTC 会话断开或显式关闭时会释放租约，租约自身也会在停止续期后到期。

取得 `epoch` 后，APP 可按 20 Hz 发 `drive.v1`。下例单位为 m/s、rad 和 rad/s。收到控制权后从正整数 `seq=1` 开始递增，松手立即发零速。车端拒绝旧 epoch 或乱序报文，并使用固定 600 ms 的底盘目标 TTL。

```json
{"epoch":"<acquire 返回>","seq":1,"chassis":{"mode":"ACKERMANN","speed_m_s":0.1,"steering_rad":0,"yaw_rate_rad_s":0}}
```

喊话开始后开放麦克风，松手发送 `talk.end` 并静音。车端把 Opus 解码为 48 kHz 单声道 PCM16，交给 robotd。现有播放器占用时返回 `AUDIO_BUSY`，已有流不会被抢占。正常松手保留短尾音，急停或会话关闭取消喊话；喊话期间允许静音等待或启用静音抑制，直到收到 `talk.end`、急停或会话关闭才结束。状态中的 `talk.phase` 可见 `idle`、`accepted`、`completed`、`failed`、`offline`，失败带 `code` 和 `message`。

配置 `--mic` 后，车端采集 48 kHz 单声道音频并编码为 Opus 实时回传，与喊话通道全双工并行且不做喊话静音截断；建议 APP 侧开启系统或 WebRTC 回声消除（AEC）、佩戴耳机或车端使用带硬件 AEC 的 USB 麦克风，避免近距回声啸叫。相机 `video` 与车端拾音 `mic` 状态均为 `inactive`、`starting`、`live` 或 `offline`。画面是否冻结由 APP 实际收帧时间判定。

## 车载采集与网络

`get_capture` 返回 `size`、`fps`、`mic`。例如 `set_capture` 的参数为
`{"epoch":"…","size":"1280x720","fps":15,"mic":"mix"}`。设置保存在车端，下次会话建链时生效。
分辨率可选 640×480、800×600、1280×720、1920×1080；输出帧率可选 10、15、20、30。
实车 UVC 摄像头以 MJPEG 采集。拾音可选 `configured`（启动参数）、`camera`、`external` 或 `mix`。
后面三项使用 [车载 ALSA 配置](deploy/95-robot-mics.conf) 中的共享录音设备；
本机唤醒使用 `VOICE_CAPTURE_DEVICE=robot_external`。

`get_uplink` 返回当前 Wi-Fi 名称、已保存的网络名称和当前连接的优先出口。
`set_uplink` 接受 `epoch`、`ssid`、`password` 和 `prefer`（`wifi` 或 `cellular`）。
已有网络留空密码会保留认证；密码不会出现在响应中。切换 Wi-Fi 可能中断当前会话。
遥控器优先等待现有 WebRTC 链路自行恢复，失效后重新申请会话；手动断开会停止重试。

## 保存动作序列

通过 `rpc.v1` 的 `put_action` 写入整条序列。下面的请求使用已保存的预设 2 和 3 创建挥手动作。

```json
{"id":12,"method":"put_action","params":{"expected_revision":"0","action":{"name":"挥手","sequence":{"motion_curve":"S_CURVE_STRONG","steps":[{"preset":"2","move_ms":4000},{"preset":"3","move_ms":1600},{"preset":"2","move_ms":1600,"hold_ms":300}]}}}}
```

编辑已有序列时，用 `list_actions` 返回的该动作 revision 填写 `expected_revision`。`motion_curve` 可选 `SERVO_NATIVE`（默认，舵机自行到位）、`S_CURVE`（三次缓入缓出）、`S_CURVE_STRONG`（七次缓入缓出，起步和收尾更慢）或 `CUSTOM`（自定义关键帧曲线）。选择 `CUSTOM` 时须附带 `custom_curve.keyframes`（2~16 个关键帧，每项含 `t`、`v`、`in_t`、`in_v`、`out_t`、`out_v`，起点固定 `(0,0)`、终点固定 `(1,1)`，时间严格递增且进度和手柄纵向均约束在 `[0,1]` 内）。每个 `preset` 步骤还可单独指定 `motion_curve` 与 `custom_curve` 覆盖序列默认曲线；省略则继承序列设置。曲线作用于同一手臂的相邻目标。每侧首次到位沿用该步运动时间，眼屏与颈部在步骤开始时更新一次。改变曲线强度或自定义曲线保留姿态端点、运动时长和停留时长。

序列项可以是运动预设 `preset`，也可以是一次性事件 `event`。事件可选 `eye_expression` 或 `sound`，可带 `hold_ms` 指定触发后多久进入下一项。省略即继续，事件不接收 `move_ms`。要边挥手边说话，可将语音事件放在挥手预设之前：

```json
{"name":"招手问候","sequence":{"motion_curve":"S_CURVE","steps":[{"event":{"eye_expression":"HAPPY"}},{"event":{"sound":"问候"}},{"preset":"2"},{"preset":"3"},{"preset":"2"},{"event":{"eye_expression":"NORMAL"}}]}}
```

`rpc.v1` 的 `list_sounds` 接受 `{}` 并返回 `{"names":["问候"]}`。文件为车端的 `问候.wav`，支持 PCM16 单声道或双声道。robotd 默认读取 `/var/lib/robot-remote/sounds`，可用服务环境变量 `ROBOTD_SOUNDS_DIR` 指向已有音库。预制音频、动作音效和喊话独立混音。同一路的新音效替换上一段，喊话期间另外两路降至 25% 音量。序列自然结束可播放尾音，取消或释放控制权会停止动作语音。

## 启动与切换

项目根目录执行 `cargo build --release --locked --manifest-path robot_wan/Cargo.toml`，两份二进制位于 `robot_wan/target/release/`。Debian 系 Linux 构建需要 `pkg-config`、`libasound2-dev` 和 C 编译工具链。systemd 示例从 `/opt/robot-wan/bin/` 启动。公网反代终止 TLS，并把 `/robot/v1/signal` 的 WebSocket 转发到本机 8765 的 `/v1/signal`。用 [coturn 示例](deploy/turnserver.conf.example) 配置 TURN 并开放输入端口及 UDP 中继范围。信令进程从 `WAN_ROBOT_TOKEN`、`WAN_OPERATOR_TOKEN`、`WAN_TURN_SECRET` 读取凭据，最后一个与 coturn 的 `static-auth-secret` 相同。生产示例命令：

```sh
robot-wan-signal --robot-id car-01 \
  --stun stun:turn.example.com:3478 \
  --turn 'turn:turn.example.com:3478?transport=udp'
```

Rust 车端的 TURN 连接使用 UDP，部署网络须允许车端访问 TURN 的 UDP 端口。车端配置相同的 `WAN_ROBOT_TOKEN` 和所需的 `ROBOTD_API_TOKEN`。视频和音频回传需要带 `libvpx` 与 `libopus` 的 FFmpeg，车端账号需要摄像头与声卡（`video`、`audio` 组）读取权限。配置好车载相机和 USB 麦克风时使用：

```sh
robot-link --robot-id car-01 --signal wss://robot.example.com/robot/v1/signal \
  --camera /dev/v4l/by-id/你的相机-video-index0 \
  --mic plughw:CARD=你的麦克风,DEV=0
```

车端视频固定以 640×480、15 fps 采集，麦克风固定以 48 kHz 单声道 Opus 采集。从模拟车验证视频和音频回传时可用 `--camera-format lavfi --camera testsrc=size=640x480:rate=15 --mic-format lavfi --mic sine=frequency=440:sample_rate=48000`。可省略 `--camera` 与 `--mic` 验证纯控制会话。车端设置中须启用 robotd 的 `audio.enabled` 才能播放喊话。

上线时安装并修改 [车端 systemd 模板](deploy/robot-link.service) 的信令地址、相机参数和凭据文件。随后执行 `systemctl disable --now robot-remote.service` 并启用 `robot-link.service`。两个服务配置为互斥，避免同时读取蓝牙手柄。旧网页服务文件和资产留作回退，蓝牙手柄绑定沿用运行账号的 `~/.config/robot-remote/gamepad.json`。公网信令另有 [systemd 模板](deploy/robot-wan-signal.service)。

本地先构建 `robotd-rs` 和 `robot_wan` 的 debug 二进制，再用 `uv run --extra wan-test python -m unittest discover -s robot_wan/tests -v` 启动测试对端。测试使用 FFmpeg 合成相机和模拟麦克风。跨网 NAT/TURN、实车 UVC 与 ALSA 端到端延迟应在各自的实际环境中验证。

## 底盘登录与音频控制

打开导航页时先发一次 `nav_query` 的 `login_default`，由 robot-link 读取 systemd 服务凭据 `navigation-password` 并以 admin 登录。部署时可在 robot-link.service 的 [Service] 中配置 `LoadCredential=navigation-password:/etc/robot-wan/navigation-password`，凭据文件仅允许 root 读取。未配置或登录失败时客户端显示手动登录。Linux 下底盘 HTTP 仅走 eth0。

预制音频状态见 `audio.preset`。向 `speaker` 传入当前 `expected_stream` 和 `paused`、`seek_ms` 或 `stop`，避免旧面板操作影响新曲目。

## 关节目标流

动捕适配器把输入转换为按关节顺序排列的弧度值，调用 `useWanClient().sendArmFrame({ left_arm: [0, 0.2, 0.3, 0] })`。建议 20 Hz，每帧给出要控制的每条手臂的全部四轴。返回 true 仅表示已交给通道。报文示例：

```json
{"epoch":"当前租约 epoch","seq":12,"tick":20348,"left_arm":[0,0.2,0.3,0],"right_arm":[0,-0.1,0,0]}
```

`tick` 原样回显最近 `state.v1.arm_stream.tick` 的车端单调毫秒值。车端拒绝过期租约、乱序、重复和年龄超过 350 ms 的帧，只取最新目标，最快每 50 ms 下发一次。当前舵机按 60 ms 行程执行，断流不外推；释放租约和急停仍走 robotd 停止路径。状态中的 `arm_stream.dropped` 计拒收或执行失败，不计被新帧覆盖的中间样本，`error` 为最近一次执行错误。

示教切换通过可靠的 `targets` RPC，参数为 `{epoch,teaching:{right_arm:false,free:true}}`。free=false 表示在当前读数恢复保持。不能附带 targets 或写入动作序列。`RobotState.teaching_mask` 的低两位分别对应左、右臂。采集仍用 `capture_preset`。

腰部使用可靠的 `targets` RPC，参数为 `{epoch,targets:{waist:{yaw_rad,duration_ms}}}`，角度为相对标定零位的弧度。预设动作时间为 1～9999 ms，手动控制省略时间或填 0 时直接设目标。采集页要求先驻车，导航和卸力示教期间禁止手动下发。状态读取 `devices.waist.joint_position_rad`，采集时在 `capture_preset` 中指定 `waist:true`。不含腰部的预设不会改变该轴目标。

自研无刷臂沿用关节空间接口，后续在 robotd 的臂驱动中接入 H7。插值、位置闭环和失联保持由下位机按本地周期执行，公网帧不作为控制时钟。

## 导航

`state.v1.nav` 中 `work` 是底盘工作状态，`pose` 是栅格坐标和顺时针角度，过期分别置空。地图 PNG 用同一请求 ID 的 `{type:"map_chunk",id,data}` 依次传送 base64，最终 `reply.result.length` 为总字符数。选点 `goal` 和初始化定位 `init` 传地图名、像素栅格 x/y 与航向角；已存点 `point` 传点 ID。road=true 沿路网。任务期间暂停手动驾驶，收到停止应答后恢复。`trail` 传当前地图名，沿建图路径循线一次。

建图操作立即返回 `{pending:op}`。请求执行中 `nav.mapping.pending` 为操作名，驾驶和其他建图操作暂停，续租照常处理。底盘应答或超时后该字段清空，`nav.mapping.message` 给出结果，待下一帧 `work` 确认是否正在建图（`robotStatus == 2` 或 `robotMapStatus == 2`）。建图中允许手动驾驶。`live_image` 取最近 3 秒内的实时 PNG，沿用地图分片协议，无新鲜图像时返回 null。

### 地图作业与维护

`nav.tools=true` 表示车端支持以下扩展。读取用 `nav_query`，写入用带控制权 `epoch` 的 `nav_task`，地图名使用 `map`。写入前结束导航、动作和示教。更新和删除前车端核对记录 ID 所属地图。

- 读取 `points / routes / roads / walls`。新增或更新用 `point_save / route_save / road_save`，更新传 `id`。点位传 `pointName,pointSn,x,y,angle,type,remark`，路径传 `pathName,pathSn,points,remark`（points 为点位编号数组），路网传 `graph,remark`（graph 为有向邻接对象，车端转换为字符串）。删除用 `point_delete / route_delete / road_delete` 和 `id`。以 `route` 加 `id` 下发一次路径巡航。
- `wall_add / wall_update` 传 `points:[[x,y],…],closed,remark`，围栏首尾由车端闭合。更新或 `wall_delete` 传 `id`。`erase` 传多边形 `points`。
- `laser` 按需读取 `front/back/camera`，返回栅格点数组，超过 3 秒无数据置空。`clear_cost` 要求当前地图、驻车及静止反馈。
- `export` 返回原始文件的 base64 分片。沿用 `map_chunk`，最终结果带 `format:"archive",name,length`；点云、虚拟墙、路径和路网以 `format:"json"` 传分片 JSON，长度按 JS 字符串计。原有 PNG 协议不变。
- `upload` 以 `id,offset,chunk` 在会话中顺序暂存文件，每片最多 36000 原始字节，chunk 为 base64，返回已收字节数。上限 32 MiB。`nav_task` 的 `import` 传同一 `id`、文件名 `name` 和总字节数 `size`，车端使用 multipart 字段 `file` 导入。与建图一样，等待 `nav.mapping.operation` 对应的 `pending` 清空，检查 `success` 和 `message`。
