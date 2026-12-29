#!/bin/sh
set -eu
export LC_ALL=C
profile=robot-wired-rescue
address=192.168.77.1/30
ip link show eth0 >/dev/null
if ! nmcli connection show "$profile" >/dev/null 2>&1; then
    # 独立维修地址不等待 DHCP，也不改 eth0 在普通局域网里的连接配置。
    nmcli connection add type macvlan con-name "$profile" ifname rescue0 dev eth0 mode bridge \
        ipv4.method manual ipv4.addresses "$address" ipv4.never-default yes \
        ipv6.method disabled connection.autoconnect yes
fi
if [ "$(cat /sys/class/net/eth0/carrier 2>/dev/null || echo 0)" = 1 ]; then
    nmcli --wait 15 connection up "$profile"
    ip -4 address show dev rescue0 | grep -F "$address"
else
    echo '有线口没有载波；插入网线后核对维修地址。'
fi
nmcli -g connection.autoconnect,macvlan.parent,ipv4.addresses,ipv4.never-default connection show "$profile"
