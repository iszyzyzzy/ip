# 树莓派网络恢复与遥控热点

依赖 Raspberry Pi OS 的 NetworkManager、Netplan、python3-yaml 和 dnsmasq。
在客户端 Wi-Fi 已连接时安装：

```sh
sudo sh install.sh
```

更新脚本与服务时也运行此命令，保留已有热点密码、模式和恢复基线。

安装自动备份当前可用的 `/etc/netplan/*.yaml` 到
`/var/lib/robot-network/netplan/`。开机在 NetworkManager 启动前检查配置；
运行中每 30 秒检查一次。空配置、格式错误或 Netplan 生成失败时恢复基线，
异常文件留在 `/var/lib/robot-network/damaged-时间/`。

恢复基线不随周期检查更新，避免错误配置覆盖备份。
改过客户端网络并确认 Wi-Fi 连通后，手动更新基线：

```sh
sudo robot-network backup
```

## 调试与交付

有线直连维修：在车上运行 `sudo sh install-wired-rescue.sh`。网线从电脑直连树莓派，
电脑有线口设为 `192.168.77.2/30`（掩码 `255.255.255.252`），网关和 DNS 留空，
用 `ssh iprpi@192.168.77.1` 登录。不需要路由器；eth0 原有 DHCP 配置保留。

### 与松灵导航共用 eth0

确认 `10.7.5.98` 未被占用，通过 Wi-Fi 或 4G 进入车端，在本目录运行
`sudo sh install-navigation.sh`。它将 eth0 的首选配置切换为 `10.7.5.98/24`，
保留独立的 rescue0，并且不给导航口设置默认路由。同步更新 `robot-network.py`
（运行 `sudo sh install.sh`），避免底盘专线阻止 fallback 热点启动。
`ip route get 10.7.5.99` 应显示 eth0 和源地址 10.7.5.98。

- 用交换机同时接电脑、树莓派和底盘时，电脑可设 `10.7.5.97/24` 访问树莓派 .98 和底盘 .99；
  需要有线救援时另配 `192.168.77.2/30`。两者网关、DNS 均留空。不能复用底盘 IP。
- 只有一条线时，拔掉底盘再直连电脑，原救援地址照用，此时无导航链路。
- 还原普通有线 DHCP：`sudo nmcli connection modify robot-navigation connection.autoconnect no`，
  然后 `sudo nmcli connection down robot-navigation`，再启用原有线连接。

场馆 Wi-Fi + USB 4G 双出口使用 `venue`。先保存场馆 Wi-Fi 并开启自动连接，确认 4G 能单独访问
`https://www.zhouyi619.top/robot-wan/healthz`。在已安装上述网络服务的车上更新脚本并启用：

```sh
sudo install -m 755 robot-network.py /usr/local/sbin/robot-network
sudo install -m 644 95-robot-uplink.conf /etc/NetworkManager/conf.d/
sudo nmcli general reload conf
sudo robot-network mode venue
sudo systemctl start robot-network.service
nmcli networking connectivity check
nmcli -f GENERAL.DEVICE,GENERAL.IP4-CONNECTIVITY device show
ip -4 route
```

两个出口同时保持连接。NetworkManager 每 2 秒分接口探测信令服务，单次超时 1 秒，对不通的出口降低路由优先级。
这是出口探测周期，WebRTC 重连另需时间，不能用探测周期估算停车时间。
两路都通时，采用默认配置的场馆 Wi-Fi 优先于 USB 4G。已有连接配置显式指定的 metric 优先于此默认值。
场馆模式会在周期检查时恢复 wlan0 的自动连接。测试 4G 优先使用客户端调整出口优先级，保留 Wi-Fi 供 SSH 维护。
新版客户端会在公网出口切换后自动重建遥控会话。场馆模式不会自动开启救援热点；若当前通过救援热点操作，
切换此模式会断开热点。恢复原路由策略可移除 `95-robot-uplink.conf` 并重载 NetworkManager 配置。

默认 `fallback`：优先使用原有有线或无线连接，连续失联 90 秒后开启热点。
检查间隔为 30 秒，开机首次检查在 20 秒后，首次启动的救援热点通常在约两分钟内出现。
有可用局域网地址就视为连通，不要求互联网访问。
热点开启后保持，避免维修期间断开手机。

交付使用常驻热点模式，下次检查生效，当前客户端 Wi-Fi 会断开；重启后仍为热点：

```sh
sudo robot-network mode hotspot
```

热点名 `ip-rpi-control`，2.4 GHz / WPA2，固定地址 `192.168.50.1`。
密码在设备上随机生成，可通过 SSH 查询：

```sh
sudo sed -n 's/^psk=//p' /var/lib/robot-network/hotspot.nmconnection
ssh iprpi@192.168.50.1
```

手机需保留这个没有互联网的 Wi-Fi 连接。网页遥控网关若监听 `0.0.0.0:8080`，
地址为 `http://192.168.50.1:8080/`；网关进程需单独启动。

恢复客户端模式：

```sh
sudo robot-network mode fallback
sudo nmcli connection up netplan-wlan0-Lab107
```

连接热点时执行第二条会断开热点，可重新连接 `Lab107` 后访问树莓派。
热点模式保留以太网连接能力。热点配置每次从独立基线加载到 `/run`，
不依赖 Netplan 的 `90-NM` 文件。

查看日志与停用：

```sh
sudo journalctl -u robot-network-prepare -u robot-network --no-pager -n 50
sudo systemctl disable --now robot-network.timer
sudo systemctl disable robot-network-prepare.service
```

## EC200A 上电与掉线重拨

车上已确认的 AT 口是 `/dev/ttyUSB2`。模块插好后运行一次：

```sh
sudo sh install-cellular.sh /dev/ttyUSB2
```

安装时记录该接口的 USB by-id 路径。开机 10 秒后开始检查，之后每 30 秒检查一次；
模块晚插也会接入。USB 数据连接已建立时不重拨，断开时使用上下文 1 发起单次拨号。
公网出口仍由 NetworkManager 按可达性选择。查看状态：`systemctl status robot-cellular.timer`；
查看拨号日志：`journalctl -u robot-cellular -b`。

## 已知问题

恢复服务用于配置丢失或损坏后的连入；SD 卡、文件系统或系统无法启动时仍需离线修复。
树莓派单个 `wlan0` 在客户端与热点间切换，不能同时连接 Lab107 和提供此热点。

2026-11-10 已在 Pi 5 实测进入 AP 模式、配置 `192.168.50.1/24`、启动 DHCP、
保持 SSH 监听并自动返回 Lab107；配置损坏恢复和切换条件通过 5 项隔离测试。
尚未做手机入网、网页遥控及重启验证。
