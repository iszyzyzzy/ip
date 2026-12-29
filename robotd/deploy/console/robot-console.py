"""让内核处理 USB 键盘和本机登录，只把 tty2 的画面映射到两块圆屏。"""
import fcntl
from collections import deque
import os
from pathlib import Path
import signal
import struct
import subprocess
import sys
import termios
import time

ACTIVE = Path("/sys/class/tty/tty0/active")
PANELS = ("1f00118000", "1f00130000")
SERVICES = ("robotd", "robot-link", "eyes-render")
COLS, ROWS = 64, 28
PALETTE = ("000000", "3569df", "44b868", "39b7c7", "e85757", "c15dcc", "d9a43c", "dddddd",
           "898989", "84abff", "73ee8c", "7be6ee", "ff8181", "ef8aff", "ffe17a", "ffffff")


def render():
    import pykms
    from PIL import Image, ImageDraw, ImageFont

    # tty1 在实车上自动登录。限定读取 tty2，不随当前 VT 切换到其他会话。
    with open("/dev/tty2", "r+b", buffering=0, opener=no_ctty) as tty:
        fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("4H", ROWS, COLS, 0, 0))
    font = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 13)
    wide = ImageFont.truetype("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 13)
    outputs = []
    for bus in PANELS:
        card = pykms.Card(f"/dev/dri/by-path/platform-{bus}.dsi-card")
        connector = card.get_first_connected_connector
        fb = pykms.DumbFramebuffer(card, 720, 720, "XR24")
        if card.crtcs[0].set_mode(connector, fb, connector.get_default_mode()) != 0:
            raise RuntimeError(f"{bus} 无法接管眼屏")
        outputs.append((card, fb, fb.map(0).cast("B")))

    previous = None
    while ACTIVE.read_text().strip() == "tty2":
        screen = Path("/dev/vcsa2").read_bytes()
        chars = Path("/dev/vcsu2").read_bytes()
        if (screen, chars) != previous:
            previous = screen, chars
            rows, cols, cx, cy = screen[:4]
            if (rows, cols) != (ROWS, COLS):
                raise RuntimeError(f"tty2 尺寸异常：{cols}×{rows}")
            image = Image.new("RGB", (720, 720))
            draw = ImageDraw.Draw(image)
            for i, (code,) in enumerate(struct.iter_unpack("=I", chars)):
                x, y = 104 + i % COLS * 8, 136 + i // COLS * 16
                attr = screen[5 + 2*i]
                if attr & 0x70:
                    draw.rectangle((x,y,x+7,y+15), "#" + PALETTE[(attr >> 4) & 7])
                if 32 < code <= 0x10ffff and code != 0xffff:
                    draw.text((x,y), chr(code), "#" + PALETTE[attr & 15], font=wide if code>0x2fff else font)
            x, y = 104 + cx * 8, 136 + cy * 16
            draw.rectangle((x,y+14,x+7,y+15), "#68e9c0")
            # 眼屏安装角为顺时针 270°，Pillow 的 ROTATE_90 是逆时针。
            data = image.transpose(Image.Transpose.ROTATE_90).tobytes("raw", "BGRX")
            for _, _, buf in outputs:
                buf[:] = data
        time.sleep(0.08)


def no_ctty(path, flags):
    return os.open(path, flags | os.O_NOCTTY)


def faults(history):
    # Restart=on-failure 可能让服务一直在重启，而不会进入 failed。
    result = subprocess.check_output(
        ["systemctl", "show", "-p", "Id,ActiveState,NRestarts", *SERVICES],
        text=True, timeout=4)
    failed = set()
    for block in result.strip().split("\n\n"):
        info = dict(line.split("=", 1) for line in block.splitlines())
        name = info["Id"].removesuffix(".service")
        series = history[name]
        count = int(info["NRestarts"])
        if series and count < series[-1]:
            series.clear()
        series.append(count)
        if info["ActiveState"] == "failed" or count - series[0] >= 3:
            failed.add(name)
    return failed


def watch():
    # 一次故障只触发一次，避免用户切回眼屏时被反复抢占。
    failed = set()
    history = {name: deque(maxlen=7) for name in SERVICES}
    next_check = 0
    while True:
        if time.monotonic() >= next_check:
            next_check = time.monotonic() + 5
            current = faults(history)
            if current - failed:
                print("服务故障，切入 tty2：", sorted(current - failed), flush=True)
                subprocess.run(["chvt", "2"], check=True, timeout=5)
            failed = current
        if ACTIVE.read_text().strip() == "tty2":
            subprocess.run(["systemctl", "start", "getty@tty2"], check=True, timeout=10)
            subprocess.run(["systemctl", "stop", "eyes-render"], check=True, timeout=15)
            try:
                subprocess.run([sys.executable, "-I", __file__, "render"], check=True)
            finally:
                subprocess.run(["systemctl", "--no-block", "start", "eyes-render"])
        time.sleep(0.3)


if __name__ == "__main__":
    if sys.argv[1:] == ["render"]:
        render()
    else:
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
        watch()
