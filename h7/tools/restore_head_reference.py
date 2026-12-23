"""在 robotd 打开 H7 串口前，从已标定的编码器端点恢复机械中点。"""

import argparse
import json
import time
from pathlib import Path

from dm_can import Bridge


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=Path, required=True)
    parser.add_argument("--calibration", type=Path, required=True)
    parser.add_argument("--channel", type=int, choices=(1, 2, 3), default=2)
    args = parser.parse_args()

    configuration = json.loads(args.calibration.read_text(encoding="utf-8"))
    axes = (("yaw", 1, "gm6020"), ("pitch", 2, "dm4310"))
    ranges = {axis: configuration[axis]["encoder_range"] for axis, _, _ in axes}
    deadline = time.monotonic() + 15
    while not args.port.exists():
        if time.monotonic() >= deadline:
            raise TimeoutError(f"H7 串口未上线：{args.port}")
        time.sleep(0.2)

    with Bridge(str(args.port), timeout=0.8) as bridge:
        info = bridge.info()
        if tuple(map(int, info["firmware"].split("."))) < (1, 3, 6):
            raise RuntimeError("当前头腰接线恢复机械中点需要 H7 v1.3.6 或更高版本")
        # DM4340P 需要收到停机帧才会在卸力时给出位置反馈。
        bridge.motor_stop(channel=args.channel)
        while True:
            state = bridge.motor_status(args.channel)
            if all(state[key]["feedback_age_ms"] is not None
                   and state[key]["feedback_age_ms"] < 60 for _, _, key in axes):
                break
            if time.monotonic() >= deadline:
                raise TimeoutError("等待云台两轴的编码器反馈超时")
            time.sleep(0.1)
        for axis, motor, _ in axes:
            bridge.set_motor_encoder_range(motor, ranges[axis], args.channel)
            result = bridge.motor_home_status(motor, args.channel)
            if result["phase"] != 3:
                raise RuntimeError(f"{axis} 机械中点恢复失败：{result}")
            print(f"{axis} 机械中点已恢复，端点 {result['min_deg']:.2f}° / {result['max_deg']:.2f}°",
                  flush=True)


if __name__ == "__main__":
    main()
