#!/bin/sh
set -eu
cd "$(dirname "$0")"
port=$(readlink -e "${1:?请指定已确认的 EC200A AT 口}")
for link in /dev/serial/by-id/*; do
    if [ "$(readlink -f "$link")" = "$port" ]; then
        printf 'CELLULAR_PORT=%s\n' "$link" >/etc/robot-cellular.env
        install -m 755 robot-cellular.py /usr/local/sbin/robot-cellular
        install -m 644 robot-cellular.service robot-cellular.timer /etc/systemd/system/
        systemctl daemon-reload
        systemctl enable --now robot-cellular.timer
        systemctl start robot-cellular.service
        exit 0
    fi
done
echo "未找到 $port 的稳定 USB 串口路径" >&2
exit 1
