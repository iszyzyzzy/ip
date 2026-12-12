# IP 机器人架构

[两页 draw.io 源文件](IP机器人架构.drawio) · [单独编辑软件页](software.drawio)

在整机页的图层面板中选中「实物照片」，把照片拖入画布，等比缩放到对应的虚线框内。偏航和俯仰电机共用一框，功放和扬声器共用一框，左右臂共用一框。放好后隐藏「照片定位框」图层，再导出整机页。

![整机架构：头部交互、主控模块、移动底盘、云端问答、胸部摄像头和双臂](hardware.svg)

**主控模块**由树莓派 5、达妙 H723 和 HAT 扩展板组成。三块板与头部交互模块都装在头部。胸部摄像头通过 USB 把画面和声音送到树莓派。

沿橙色供电线从底盘看，24 V 电源在第一个分线点分出一路给 H723，再由 H723 给头部电机供电。另一路在第二个分线点接入音频功放和 HAT。HAT 为树莓派提供 5 V、双臂舵机提供 12 V，并为双眼屏提供 1.8 V、2.8 V 和背光驱动所需的 5 V。

H723 用 CAN1（500 kbit/s）连接底盘，用 CAN2（1 Mbit/s）控制两台头部电机。树莓派通过 HAT 的两路单线串口分别控制左右臂，每路 115200 baud。对应的[实车接口记录](../../robotd/docs/pi5-car-20261029.md)和[头部电机配置](../../h7/docs/motors.md)列出了通道和设备地址。

## 一条遥控指令如何到达设备

![软件架构与通信：遥控终端、网关、语音服务、控制中枢与设备接口](software.svg)

桌面遥控器和车上的 `robot-link` 通过 WSS 接入公网中继服务器。图中的「协助建立」指 [WebRTC 会话协商](../../robot_wan/API.md)：`robot-wan-signal` 验证双方身份并交换连接信息。双方优先直连，无法直连时由 `coturn` 转发数据。

以转头为例，桌面端通过 WebRTC 的 `rpc.v1` 发送头部目标，`robot-link` 通过 gRPC 交给 `robotd`。后者经 USB CDC 把目标发给 H723，H723 通过 CAN2 控制两台电机。设备反馈汇入 `robotd`，再由 `robot-link` 通过 `state.v1` 回传。

## 三条 gRPC 连接

蓝色框标出主要进程，黄色框表示硬件，绿色虚线框表示云端服务。语音交互模块包含本机唤醒后的播报功能。

| 调用方 → 服务端 | 传输地址 | 接口与用途 |
| --- | --- | --- |
| `robot-link` → `robotd` | TCP，默认 `127.0.0.1:50051` | [RobotControl](../../robotd/proto/robot.proto)：下发目标、获取状态、播放音频 |
| 语音交互模块 → `robotd` | TCP，`127.0.0.1:50051` | [RobotControl.PlayAudio](../../robotd/proto/robot.proto)：本机唤醒后流式播放合成语音 |
| `robotd` → `eyes` | Unix 域套接字，实车配置示例：`unix:/run/robot-eyes/control.sock` | [EyeControl](../../eyes/proto/eyes.proto)：下发视线和表情，回读渲染状态 |

## 语音交互与现场拾音

**面对机器人说话**时，头部 USB 麦克风负责拾音。[语音交互模块](../../robot_voice/README.md) 在树莓派上检测唤醒词、识别语音，再通过 4G 将提问文本发给 DeepSeek。收到回答后，模块逐句合成语音，通过 gRPC 交给 `robotd` 播放。

**从桌面端发起对话**时，语音先经 WebRTC 的 `voice.v1` 通道到达 `robot-link`。它通过树莓派上的 [WebSocket 连接](../../robot_wan/src/bin/robot_link/voice_channel.rs#L57)（`ws://127.0.0.1:8091/voice`）向 `robot-voice` 发送音频。识别文字、回答和合成音频沿同一连接返回。`robot-link` 把文字回传给桌面端，把音频交给 `robotd` 播放。

**远程听取现场声音**时，[robot-link](../../robot_wan/API.md) 可选头部麦克风、胸部摄像头内置麦克风或两路混音。声音通过 Opus 音轨回传，画面通过 VP8 视频轨回传。

## 程序名与源码对照

| 职责 | 程序或包名 | 源码入口 |
| --- | --- | --- |
| 桌面遥控器 | `robot-teleop-client` | [client](../../client/) |
| 公网中继服务器：会话协商 | `robot-wan-signal` | [robot_wan/src/bin/robot-wan-signal.rs](../../robot_wan/src/bin/robot-wan-signal.rs) |
| 公网中继服务器：数据转发 | `coturn` | [TURN 配置示例](../../robot_wan/deploy/turnserver.conf.example) |
| 遥控网关 | `robot-link` | [robot_wan/src/bin/robot-link.rs](../../robot_wan/src/bin/robot-link.rs) |
| 语音交互 | `robot-voice` | [robot_voice/service.py](../../robot_voice/service.py) |
| 整机控制中枢 | `robotd` | [robotd-rs](../../robotd-rs/) |
| 调试客户端 | `robotctl` | [robotd/client.py](../../robotd/client.py) |
| 双眼渲染 | `eyes` | [eyes](../../eyes/README.md) |
| 运动控制固件 | `h7` 工程 | [h7](../../h7/README.md) |
| 联网与掉线恢复 | `robot-network`、`robot-cellular` | [robotd/deploy/network](../../robotd/deploy/network/README.md) |

`robot-wan-signal` 和 `robot-link` 来自同一个 Rust 包 `robot-wan`，源码在 `robot_wan/`。`robotd-rs/` 是 Rust 服务端；`robotd/` 保存 Python 客户端、协议定义和部署文件。
