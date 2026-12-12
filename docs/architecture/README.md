# IP 机器人架构

[用 draw.io 编辑两页架构图](IP机器人架构.drawio)。在整机页的图层面板中选中「实物照片」，把照片拖入画布，等比缩放到对应的虚线框内。放好后隐藏「照片定位框」图层，再导出整机页。

![整机架构：头部交互、主控与供电、移动底盘、遥控与联网、胸部视觉和双臂](hardware.svg)

**头部交互模块**包括偏航和俯仰电机、麦克风、双眼屏和音响。三块控制板也装在头部，图中按职责单列。胸口摄像头通过 USB 把画面送到树莓派。

底盘的 24 V 电源经过两次分线：第一次分给 H723 和第二个分线器，第二次分给 HAT 和音响。H723 为头部电机供电，HAT 为树莓派、双眼屏和双臂舵机供电。

H723 用 CAN1（500 kbit/s）连接底盘，用 CAN2（1 Mbit/s）控制两台头部电机。树莓派通过 HAT 的两路单线串口分别控制左右臂，每路 115200 baud。对应的[实车接口记录](../../robotd/docs/pi5-car-20261029.md)和[头部电机配置](../../h7/docs/motors.md)列出了通道和设备地址。

## 一条遥控指令如何到达设备

![软件架构与通信：遥控终端、网关、语音服务、控制中枢与设备接口](software.svg)

以桌面端的转头操作为例：`robot-wan-signal` 负责双方认证和会话协商。连接建立后，桌面端通过 WebRTC 的 `rpc.v1` 发送头部目标，`robot-link` 通过 gRPC 交给 `robotd`。后者经 USB CDC 把目标发给 H723，H723 通过 CAN2 控制两台电机。设备反馈汇入 `robotd`，再由 `robot-link` 通过 `state.v1` 回传。

公网网关和局域网网关都能读取车载蓝牙手柄，[部署时二选一](../../robot_wan/deploy/robot-link.service)。网页端经 `robot-remote` 接入，和桌面端共用同一套[整机控制接口](../../robotd/proto/robot.proto)。

## 两只麦克风各自做什么

**面对机器人说话**时，头部 USB 麦克风负责拾音。[robot-voice](../../robot_voice/README.md) 在树莓派上唤醒并识别语音，通过 EC200A 4G 或 Wi-Fi 将提问文本发给 DeepSeek。收到回答后，车端调用讯飞逐句合成语音，`robot-voice-play` 通过 gRPC 的 `PlayAudio` 交给 `robotd` 播放。

**远程听取现场声音**时，[robot-link](../../robot_wan/API.md) 可选头部麦克风、胸部摄像头内置麦克风或两路混音。声音通过 Opus 音轨回传，画面通过 VP8 视频轨回传。操作员发起对话时，桌面端用 `voice.v1`，网页端用 `/voice`，车端网关通过 `ws://127.0.0.1:8091/voice` 接入语音服务。

## 程序名与源码对照

| 职责 | 程序或包名 | 源码入口 |
| --- | --- | --- |
| 桌面遥控器 | `robot-teleop-client` | [client](../../client/) |
| 网页遥控器 | `web_remote_control` | [web_remote_control](../../web_remote_control/) |
| 公网信令 | `robot-wan-signal` | [robot_wan/src/bin/robot-wan-signal.rs](../../robot_wan/src/bin/robot-wan-signal.rs) |
| 车载公网网关 | `robot-link` | [robot_wan/src/bin/robot-link.rs](../../robot_wan/src/bin/robot-link.rs) |
| 车载局域网网关 | `robot-remote` | [robot_remote/server.py](../../robot_remote/server.py) |
| 语音唤醒、识别与合成 | `robot-voice` | [robot_voice/service.py](../../robot_voice/service.py) |
| 本机唤醒后的语音播放 | `robot-voice-play` | [robot_wan/src/bin/robot-voice-play.rs](../../robot_wan/src/bin/robot-voice-play.rs) |
| 整机控制中枢 | `robotd` | [robotd-rs](../../robotd-rs/) |
| 调试客户端 | `robotctl` | [robotd/client.py](../../robotd/client.py) |
| 双眼渲染 | `eyes` | [eyes](../../eyes/README.md) |
| 运动控制固件 | `h7` 工程 | [h7](../../h7/README.md) |
| 联网与掉线恢复 | `robot-network`、`robot-cellular` | [robotd/deploy/network](../../robotd/deploy/network/README.md) |

`robot_wan/` 是 Rust 包 `robot-wan` 的目录，同一个包构建出信令、车载公网网关和语音播放三个程序。`robotd-rs/` 是 Rust 服务端；`robotd/` 保存 Python 客户端、协议定义和部署文件。
