#!/bin/sh
set -eu

# 导航只走本地子网，默认路由继续由 Wi-Fi 和蜂窝网络提供。
profile=robot-navigation
if ! nmcli connection show "$profile" >/dev/null 2>&1; then
    nmcli connection add type ethernet ifname eth0 con-name "$profile" \
        ipv4.method manual ipv4.addresses 10.7.5.98/24 ipv4.never-default yes \
        ipv6.method disabled connection.autoconnect yes connection.autoconnect-priority 50
fi
if [ "$(cat /sys/class/net/eth0/carrier 2>/dev/null || echo 0)" = 1 ]; then
    nmcli --wait 15 connection up "$profile"
    ip -4 route get 10.7.5.99
fi
sh "$(dirname "$0")/install-wired-rescue.sh"
