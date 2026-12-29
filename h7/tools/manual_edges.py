"""手动寻边：仅失能并读取反馈，不发送运动目标。"""
import argparse
import math
import statistics
import time

from dm_can import Bridge


def count(frame, yaw):
    if frame.channel != 2 or frame.flags or len(frame.data) != 8:
        return None
    if yaw and frame.can_id == 0x208:
        return int.from_bytes(frame.data[:2], "big")
    if not yaw and frame.can_id == 0x12 and frame.data[0] == 2:
        return int.from_bytes(frame.data[1:3], "big")


def measure(board, yaw):
    # 采用相对起点的展开坐标，避免偏航跨过编码器零点时把两端颠倒。
    period = 8192 if yaw else 65536
    degree = period / 360 if yaw else 65535 / 25 * math.radians(1)
    start = None
    last = time.monotonic()
    edges = []
    samples = []
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        frame = board.recv(0.25)
        now = time.monotonic()
        if frame is None or now - last > 0.25:
            raise TimeoutError("反馈中断")
        raw = count(frame, yaw)
        if raw is None:
            continue
        last = now
        if start is None:
            start = raw
            board.request(0x17, 0, bytes([1]))
        pos = (raw - start + period // 2) % period - period // 2
        if abs(pos) < 5 * degree or (edges and pos * edges[0] >= 0):
            samples.clear()
            continue
        if not samples or abs(samples[0] - pos) > 0.3 * degree:
            samples = []
            since = now
        samples.append(pos)
        if now - since >= 1.5:
            edges.append(round(statistics.median(samples)))
            board.request(0x17, 0, bytes([len(edges) + 1]))
            samples.clear()
            if len(edges) == 2:
                return [(start + x) % period for x in sorted(edges)]
    raise TimeoutError("未测到两个端点，请从行程中间开始")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True)
    parser.add_argument("--axis", choices=["yaw", "pitch"], required=True)
    args = parser.parse_args()
    with Bridge(args.port) as board:
        if not board.info()["capabilities"] & 0x40:
            raise RuntimeError("需要支持蜂鸣提示的 H7 固件")
        board.motor_stop(channel=2)
        print(args.axis, measure(board, args.axis == "yaw"))
