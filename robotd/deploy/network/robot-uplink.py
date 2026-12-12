#!/usr/bin/python3
"""通过 NetworkManager 保存车端 Wi-Fi，密码只从标准输入读取。"""
import json
import subprocess
import sys
import uuid

import dbus

NM = "org.freedesktop.NetworkManager"
bus = dbus.SystemBus()


def iface(path, name):
    return dbus.Interface(bus.get_object(NM, path), NM + name)


def main():
    manager = iface("/org/freedesktop/NetworkManager", "")
    settings = iface("/org/freedesktop/NetworkManager/Settings", ".Settings")
    profiles = {}
    for path in settings.ListConnections():
        connection = iface(path, ".Settings.Connection")
        data = connection.GetSettings()
        wifi = data.get("802-11-wireless", {})
        if "ssid" in wifi and str(wifi.get("mode", "")) != "ap":
            ssid = bytes(wifi["ssid"]).decode("utf-8")
            profiles[ssid] = (path, connection, data)
    dev = manager.GetDeviceByIpIface("wlan0")
    prop = dbus.Interface(bus.get_object(NM, dev), "org.freedesktop.DBus.Properties")
    active = prop.Get(NM + ".Device", "ActiveConnection")
    current = ""
    if str(active) != "/":
        ac = dbus.Interface(bus.get_object(NM, active), "org.freedesktop.DBus.Properties")
        profile = ac.Get(NM + ".Connection.Active", "Connection")
        current = next((s for s, item in profiles.items() if item[0] == profile), "")
    if sys.argv[1] == "get_uplink":
        metric = profiles[current][2].get("ipv4", {}).get("route-metric", -1) if current else -1
        print(json.dumps(dict(ssid=current, saved=list(profiles), prefer="wifi" if 0 <= metric < 100 else "cellular")))
        return
    if sys.argv[1] != "set_uplink":
        raise ValueError("未知操作")
    params = json.load(sys.stdin)
    ssid, password, prefer = params["ssid"], params.get("password", ""), params["prefer"]
    if not 1 <= len(ssid.encode()) <= 32 or prefer not in ("wifi", "cellular"):
        raise ValueError("无效的 SSID 或优先出口")
    if password and not 8 <= len(password.encode()) <= 63:
        raise ValueError("Wi-Fi 密码应为 8 到 63 字节")
    if ssid in profiles:
        path, conn, data = profiles[ssid]
        sec = data.get("802-11-wireless-security")
        if sec is not None:
            sec.update(conn.GetSecrets("802-11-wireless-security").get("802-11-wireless-security", {}))
    else:
        data = {"connection": {"id": ssid, "type": "802-11-wireless", "uuid": str(uuid.uuid4()), "interface-name": "wlan0"},
                "802-11-wireless": {"ssid": dbus.ByteArray(ssid.encode()), "mode": "infrastructure"},
                "ipv4": {"method": "auto"}, "ipv6": {"method": "auto"}}
    if password:
        sec = data.setdefault("802-11-wireless-security", {"key-mgmt": "wpa-psk"})
        if str(sec.get("key-mgmt")) not in ("wpa-psk", "wpa-psk-sha256", "sae"):
            raise ValueError("该网络不是个人密码认证")
        sec["psk"] = password
    metric = 50 if prefer == "wifi" else 650
    for family in ("ipv4", "ipv6"):
        ip = data.setdefault(family, {"method": "auto"})
        ip["route-metric"] = dbus.Int64(metric)
        ip["dns-priority"] = dbus.Int32(40 if prefer == "wifi" else 150)
    data["connection"]["autoconnect"] = dbus.Boolean(True)
    if ssid in profiles:
        conn.Update(data)
    else:
        path = settings.AddConnection(dbus.Dictionary(data, signature="sa{sv}"))
    if ssid != current or password:
        manager.ActivateConnection(path, dev, "/")
    else:
        subprocess.run(["nmcli", "device", "modify", "wlan0", "ipv4.route-metric", str(metric),
                        "ipv4.dns-priority", "40" if prefer == "wifi" else "150",
                        "ipv6.route-metric", str(metric), "ipv6.dns-priority", "40" if prefer == "wifi" else "150"], check=True, stdout=subprocess.DEVNULL)
    print('{"saved":true}')


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, dbus.DBusException, subprocess.CalledProcessError) as err:
        sys.exit(err.get_dbus_name() if isinstance(err, dbus.DBusException) else str(err))
