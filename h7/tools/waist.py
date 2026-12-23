"""独占 H7，读取两台达妙量程，并在腰部失能时记录或恢复软限位。"""
import argparse
import json
import math
import statistics
import struct
import time
from pathlib import Path

from dm_can import Bridge


def query(board, motor, identifier, payload, prefix):
    board.frames.clear()
    board.send(2, identifier, payload)
    deadline = time.monotonic() + 0.3
    while time.monotonic() < deadline:
        frame = board.recv(0.03)
        if (frame and frame.channel == 2 and not frame.flags and frame.can_id == 0x10 + motor
                and len(frame.data) == 8 and frame.data.startswith(prefix)):
            return frame.data
    raise TimeoutError(f"电机 {motor} 未返回 {prefix.hex()}，请核对 ID、供电和模式")


def ranges(board, motor):
    result = {}
    for reg, key in enumerate(("pmax", "vmax", "tmax"), 21):
        header = bytes([motor, 0, 0x33, reg])
        reply = query(board, motor, 0x7ff, header + bytes(4), header)
        value, = struct.unpack("<f", reply[4:])
        if not math.isfinite(value) or value <= 0:
            raise ValueError(f"{key} 无效")
        result[key] = value
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--capture", type=Path)
    group.add_argument("--restore", type=Path)
    args = parser.parse_args()
    with Bridge(args.port) as board:
        if board.info()["firmware"] not in ("1.3.6", "1.3.7", "1.3.8", "1.3.9", "1.3.10"):
            raise RuntimeError("需要头腰共线固件 v1.3.6～1.3.10")
        board.configure(2)
        pmax = ranges(board, 1)
        print("腰部 DM4340", pmax, flush=True)
        if not (args.capture or args.restore):
            print("俯仰 DM4340P", ranges(board, 2))
            return
        scale = 2 * pmax["pmax"] / 65535
        samples = []
        for _ in range(5):
            time.sleep(0.04)
            reply = query(board, 1, 1, b"\xff" * 7 + b"\xfd", b"\x01")
            samples.append(int.from_bytes(reply[1:3], "big"))
        if (max(samples) - min(samples)) * scale > math.radians(0.2):
            raise RuntimeError("腰部没有静止，未标定")
        reference = {"center": statistics.median(samples), **pmax}
        if args.restore:
            reference = json.loads(args.restore.read_text(encoding="utf-8"))
            if any(reference[key] != value for key, value in pmax.items()):
                raise RuntimeError("量程与标定记录不一致")
        elif args.capture.exists():
            raise FileExistsError("保留已有腰部零位，请另选文件名")
        board.request(0x16, 2, struct.pack("<Hf", reference["center"], reference["pmax"]))
        if args.restore:
            import os
            verified = os.getenv("ROBOTD_WAIST_REFERENCE")
            if verified:
                Path(verified).write_text(json.dumps(reference), encoding="utf-8")
        if args.capture:
            with args.capture.open("x", encoding="utf-8") as out:
                json.dump(reference, out)
        print("腰部已设置 ±90°，中心原始值", reference["center"], "采样", samples)


if __name__ == "__main__":
    main()
