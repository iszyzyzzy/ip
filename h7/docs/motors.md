# CDC 头部与腰部位置控制

实车接线：底盘接 CAN1（500 kbit/s），头部两轴和腰部 DM4340 共用 CAN2（1 Mbit/s），CAN3 空闲。俯仰实装 DM4340P，使用前须核对驱动器的 PMAX、VMAX、TMAX 与固件一致。

GM6020 和 DM4340P 接在同一条 CAN2 总线上，1 Mbps 经典 CAN、正常模式。H723 通过 PC13 使能这一路电机电源。默认由 H723 跑位置和速度串级闭环，俯仰和腰部输出 MIT 力矩；CDC 直接发送目标即可启动控制，省略的电机维持原目标和状态。默认配置在 `Core/Inc/motor_config.h`：

| 项目 | 默认值 |
| --- | --- |
| 共享通道 | CAN2，PB5 RX / PB6 TX |
| GM6020 拨码 ID | 4，反馈 ID 0x208，电流指令 ID 0x1FE |
| DM4340P motor CAN ID | 0x02，MIT 模式 |
| DM4340P master/反馈 ID | 0x12 |
| 腰部 DM4340 | MIT，CAN ID 0x01，Master ID 0x11 |
| 位置参考 | 头部首次反馈为初始零位，腰部须恢复已标定中心 |
| 控制周期 | 主循环按 1 ms 调度；停顿超过 10 ms 时停止 |
| 反馈超时 | 100 ms，DM 首次使能等待最多 300 ms |
| 温度停止阈值 | 80 ℃ |

两个电机各自供电，两电机与控制板 CAN_H、CAN_L、地相连，CAN 总线两端各 120 Ω。目标和反馈均为电机轴位置，没有额外传动比换算。

### 电机设置

GM6020 在 RoboMaster Assistant 中启用**内置电流环**，拨码设 ID4。[大疆官方 v1.4 手册](https://rm-static.djicdn.com/tem/17348/RoboMaster%20GM6020%E7%9B%B4%E6%B5%81%E6%97%A0%E5%88%B7%E7%94%B5%E6%9C%BA%E4%BD%BF%E7%94%A8%E8%AF%B4%E6%98%8E20231013.pdf)要求电机固件至少 1.0.11.2、调参软件至少 2.7；电流环指令使用 0x1FE / 0x2FE，±16384 对应 ±3 A。实车 ID4 占指令最后两个字节，其余槽位发送零电流。

DM4340P 在达妙调试软件中设 MIT 模式、motor ID=0x02、master ID=0x12、CAN 1 Mbps。位置、速度和力矩映射采用[达妙官方 STM32 示例](https://github.com/dmBots/motor-control-routine/tree/ae6c1031056908d3d8059f003bd015a9d6b21894/stm32%E4%BE%8B%E7%A8%8B)的编码方式。实车 DM-J4340P-2EC 寄存器 21～23 读回：位置 ±12.5 rad、速度 ±10 rad/s、力矩 ±28 Nm。默认输出限制仍为 10 Nm，因此由 H7 闭环限力，发送 MIT 力矩指令。状态中的指令出力是根据最近反馈计算的估计值，实际出力读电机反馈。配置积分、较低的力矩上限或驱动器无法编码的目标时，H723 在本地闭环并发送限幅力矩。

使用其他 CAN 通道/ID 时修改 `motor_config.h` 并重新编译，两电机仍共用其中的一个通道。CAN1、CAN3 可以独立继续使用桥接功能。电机所在通道保持经典 CAN 1 Mbps，其他模式下位置命令会被拒绝。

## 腰部零位与软限位

v1.3.8 起，主机发送目标和时长，H7 每 1 ms 插值并闭环。速度指令限幅 0.8 rad/s，力矩限幅 2 N·m，300 ms 未续期停止。v1.3.9 起，低速时按误差方向补偿最多 0.35 N·m，误差小于约 0.1° 或速度达到 0.2 rad/s 时撤掉补偿，总力矩限幅不变。

v1.3.10 起，腰部速度环在巡航段使用 PI（Kp=3.5、Ki=12）。积分最多补偿 1.4 N·m，输出饱和时不再向饱和方向累积，减速时随速度指令降低积分上限，换向清除旧方向积分。总力矩仍限幅 2 N·m。0.8 rad/s 是速度指令上限，实际速度看 `velocity_rad_s`。

腰部 DM-J4340-2EC 没有机械挡块，禁止寻边。先支撑上身、固定底盘并独占 H7。
以下命令从 h7 目录执行。第一条只查询两台电机量程；记录和恢复都会使腰部失能，不发送运动目标。

```sh
python3 tools/waist.py --port /dev/ttyACM0
python3 tools/waist.py --port /dev/ttyACM0 --capture waist.json
# 重启后使用保存的零位，不按新的姿态重新定中
python3 tools/waist.py --port /dev/ttyACM0 --restore waist.json
```

实车把记录保存在 `/etc/robotd/waist.json`。启动 robotd 前由
`robotd/deploy/waist-reference.conf` 调用 `/opt/robot/bin/waist-reference/` 下的
`waist.py` 和 `dm_can.py`。换板时同步修改服务中的串口路径。若 H7 单独重启，
待串口恢复、上身有支撑后重启 robotd，检查日志确认腰部零位恢复。

以记录的静止姿态为 0°。H7 对 CAN2 的 0x01 位置 MIT 目标执行 ±90° 检查，
不接受非零速度、前馈力矩或纯力矩控制。未恢复中心或反馈超时则拒绝使能和目标，
仍允许失能。软限位只拦截指令，不提供机械制动。输出轴单圈绝对位置不能记录线束整圈扭转。

## 头部机械限位校准

从 v1.3.7 起支持蜂鸣提示。先支撑头部并停止 robotd，独占串口。手动寻边运行
`python3 tools/manual_edges.py --port /dev/ttyACM0 --axis yaw`（俯仰用 pitch）。
一声开始，手动转到一端并停稳；两声提示换到另一端，三声表示两端已采集。仅输出计数，不自动写入。重复测量核对后再设定范围。

自动寻边会驱动电机。先用 info 确认 H7 至少为 v1.3.6，再逐轴调用：

```sh
python3 tools/dm_can.py --port /dev/ttyACM0 motor-home --axis yaw
python3 tools/dm_can.py --port /dev/ttyACM0 motor-home --axis pitch
```

检测同时使用指令出力、实际反馈出力和位置变化。两侧分别退开复碰，满足最小跨度才采用中点作为软件零点。端点和零点保存在 H7 RAM，重启后需要重新校准。日常限位在 robotd 的 `neck.yaw`、`neck.pitch` 下设定。

手动确认过两端的原始编码器计数时，可用 `motor-home --axis <yaw|pitch> --encoder-range MIN MAX` 设置中点。这个调用在电机停止时完成，不发位置目标。

车端将两轴的 `encoder_range` 保存在 `/etc/robotd/head-encoders.json`。在 robotd 的 systemd 服务中设置 `Environment=ROBOTD_HEAD_ENCODERS=/etc/robotd/head-encoders.json`，由 robotd 独占 H7 串口。每次 USB 重连后，robotd 在停止状态重新配置 CAN，按已存端点恢复两轴机械中点，收到 H7 确认后才接受云台目标。即使某轴暂时没有反馈，底盘也可单独恢复。该步骤允许从机械端点启动，软件限位用来校验后续目标。

H7 v1.3.6 可用主机侧工具低速测量：

```sh
python3 tools/calibrate_head.py --port /dev/ttyACM0 --axis yaw
python3 tools/calibrate_head.py --port /dev/ttyACM0 --axis pitch
```

工具以偏航 5°/s、俯仰 8°/s 推进位置目标，退开后复测每个端点。偏航限流 0.19 A，俯仰限力矩 1.15 N·m，向下触边时压住挡块的静态指令约为 0.4 N·m。输出包含本次校准坐标中的角度及编码器原始读数。反馈中断导致参考失效时，可加 `--rehome`，以当前姿态重建所选轴的 RAM 零点。日常限位在 robotd 的 `neck.yaw`、`neck.pitch` 下单独设置。H7 默认以首帧反馈为零点，俯仰从不同姿态上电时，坐标偏移会随之变化。

### 直接发位置

Python API 单位为 **rad**，线上的位置字段也是 rad。命令行 `--gm/--dm` 为方便操作使用**度**，工具负责转换。

```powershell
# 同时设置 GM6020=30°、DM4340P=-20°，维持位置直到 Ctrl+C。
python tools\dm_can.py --port COM7 motor-position --channel 2 --gm 30 --dm -20

# 仅控制 DM4340P=15°，运行 5 秒后停止。
python tools\dm_can.py --port COM7 motor-position --channel 2 --dm 15 --seconds 5

python tools\dm_can.py --port COM7 motor-status --channel 2
python tools\dm_can.py --port COM7 motor-stop --channel 2
python tools\dm_can.py --port COM7 motor-zero --channel 2 --mask 3
```

命令行位置工具持续读取状态；停止、Ctrl+C 或运行时间结束时发送 STOP。关闭串口或 USB 断开会停止控制，因此自己的上位机应保持同一个 CDC 会话打开。运行期间查询、修改目标和单独停止应在同一程序里完成：

```python
import math
import sys
import time
sys.path.insert(0, r'D:\code\ip\h7\tools')
from dm_can import Bridge

with Bridge('COM7') as board:
    # GM6020 上电后需要先收到反馈，查询也可确认驱动配置是否正确。
    print(board.motor_status(channel=2))
    try:
        board.motor_position(gm=math.radians(30), dm=math.radians(-20), channel=2)
        time.sleep(1)
        board.motor_position(dm=math.radians(10), channel=2)  # GM6020 继续保持 30°。
        time.sleep(1)
        board.motor_stop(mask=1, channel=2)       # DM4340P 继续保持 10°。
        print(board.motor_status(channel=2))
        time.sleep(1)
    finally:
        board.motor_stop(channel=2)
```

打开/关闭 CDC 会话时固件会清理在途 CAN 帧，正在运行的电机停止。独立启动一个 `motor-status` 命令会开启新会话，不能作为另一个占用串口程序的旁路监控。

位置是相对于软件零点的连续角度，例如 2π 为正向一圈。跨圈通过反馈展开；失联超过 100 ms 后圈数可能丢失，恢复反馈后先 STOP、ZERO，再发新目标。ZERO 只改变 H723 的参考，不发送达妙永久保存零点指令。正常收到目标 ACK 不代表已经到位，应比较状态里的实际位置、目标和故障状态。

### 控制参数

| 参数 | GM6020 | DM4340P |
| --- | --- | --- |
| position_kp | 12 | 20/3.5 |
| velocity_kp | 60 × 3/16384 | 3.5 |
| velocity_ki | 30/16384 | 0 |
| max_velocity | 20 rad/s | 10 rad/s |
| max_output | 3 A | 10 Nm |
| max_position | ±12.5 rad | ±12.5 rad |

偏航角度环的微分系数为 1，使用实测角速度，角度积分限幅为 0。速度积分限幅为 1500 个电流指令刻度，速度微分为 0。俯仰的两个比例系数相乘得到 MIT Kp=20，速度比例系数对应 MIT Kd=3.5。max_position 限制目标相对零点的绝对值。

```powershell
# 电机停止后设置 GM6020 参数，修改仅保存在 RAM。
python tools\dm_can.py --port COM7 motor-tune --channel 2 --motor 1 --position-kp 8 --velocity-kp 0.12 --velocity-ki 0.3 --max-velocity 2 --max-output 0.4 --max-position 6.28
```

首次调试可在无负载条件下先发几度目标，读取位置/输出方向，再逐步调增益和限幅。固件会在 USB 会话结束、反馈失效、驱动报错、过温、总线不可用、持续发送阻塞或调度超时时停止；恢复条件后重新发送位置才重新启动。

固件已通过交叉编译和运行实际控制代码的本机检查；尚未进行这两个电机的实机闭环调参。
