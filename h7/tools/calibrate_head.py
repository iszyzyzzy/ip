"""在独占 H7 CDC 的情况下低速探测云台机械端点。"""

import argparse
import json
import math
import time
from collections import deque

from dm_can import Bridge


CHANNEL = 2
LEAD = math.radians(4)
BACKOFF = math.radians(4)
AXES = {
    "yaw": ("gm6020", "gm", 1, 0x208, 12.0, 0.9, 0.19, 5.0, 115.0),
    "pitch": ("dm4310", "dm", 2, 0x12, 20.0 / 3.5, 3.5, 1.15, 8.0, 70.0),
}


def calibrate(bridge, axis, span_degrees, *, rehome=False, center_degrees=None):
    key, field, motor, feedback_id, kp, damping, cap, rate_degrees, _ = AXES[axis]
    span = math.radians(span_degrees)
    rate = math.radians(rate_degrees)

    def sample():
        status = bridge.motor_status(CHANNEL)[key]
        age = status["feedback_age_ms"]
        if status["fault"] != "无" or age is None or age > 60:
            raise RuntimeError(f"{axis} 反馈不可用：{status}")
        return status

    def encoder():
        for frame in reversed(bridge.frames):
            if frame.channel != CHANNEL or frame.can_id != feedback_id or frame.flags or len(frame.data) != 8:
                continue
            if axis == "pitch" and frame.data[0] & 15 != 2:
                continue
            raw = int.from_bytes(frame.data[:2] if axis == "yaw" else frame.data[1:3], "big")
            if axis == "yaw" and raw >= 8192:
                continue
            return raw
        raise RuntimeError(f"{axis} 没有读到原始编码器帧")

    bridge.motor_stop(channel=CHANNEL)
    # 目标走低速斜坡，速度环要留出扭矩余量，才能从俯仰的自重端点退开。
    bridge.motor_tune(motor, kp, damping, 0, max(rate, cap / damping), cap, channel=CHANNEL)
    time.sleep(0.3)
    first = sample()
    if abs(first["velocity_rad_s"]) > math.radians(10):
        raise RuntimeError(f"{axis} 起始时仍在转动")
    if rehome:
        bridge.motor_zero(1 << (motor - 1), channel=CHANNEL)
        first = sample()
    origin = first["position_rad"] if center_degrees is None else math.radians(center_degrees)
    if not origin - span <= first["position_rad"] <= origin + span:
        raise RuntimeError(f"{axis} 当前角度不在指定的搜索窗口内")
    print(json.dumps({"axis": axis, "start_deg": first["position_deg"],
                      "start_encoder": encoder()}, ensure_ascii=False), flush=True)

    def track(goal, *, direction=0):
        start = sample()["position_rad"]
        if not origin - span <= goal <= origin + span:
            raise RuntimeError(f"{axis} 已到搜索行程上限")
        target = start
        window = deque()
        # 俯仰向下找端点时重力已经助推，静态触边力矩限制在约 0.4 N·m。
        effort_limit = 0.4 if axis == "pitch" and direction > 0 else cap
        positive_lead = effort_limit / (kp * damping) if axis == "pitch" and direction > 0 else LEAD
        start_time = time.monotonic()
        previous = start_time
        previous_position = start
        deadline = start_time + abs(goal - start) / rate + 3
        while previous < deadline:
            feedback = sample()
            actual = feedback["position_rad"]
            now = time.monotonic()
            if abs(actual - origin) > span + math.radians(1):
                raise RuntimeError(f"{axis} 超出搜索行程，当前位置 {math.degrees(actual):.2f}°")
            # GM6020 的整数 rpm 可能瞬时跳码，结合两个位置样本确认实际移动过快。
            if now - previous >= 0.02 and abs(actual - previous_position) > math.radians(35) * (now - previous):
                speed = math.degrees((actual - previous_position) / (now - previous))
                raise RuntimeError(f"{axis} 超速 {speed:.1f}°/s，当前位置 {math.degrees(actual):.2f}°")
            if abs(actual - target) > math.radians(8):
                raise RuntimeError(f"{axis} 跟不上目标，当前位置 {math.degrees(actual):.2f}°")

            effort = direction * feedback["output"]
            if direction and effort > effort_limit * 0.45:
                window.append((now, actual, effort))
                if now - window[0][0] >= (0.40 if axis == "yaw" else 0.24):
                    positions = [p for _, p, _ in window]
                    efforts = [u for _, _, u in window]
                    # 偏航可能在到达挡块前已经限流，持续限流时也可进入回退复测。
                    effort_changed = max(efforts) - min(efforts) >= effort_limit * 0.13
                    yaw_saturated = axis == "yaw" and min(efforts) >= effort_limit * 0.90
                    if max(positions) - min(positions) <= math.radians(0.35) and (effort_changed or yaw_saturated):
                        return actual, encoder()
                    window.popleft()
            elif not direction and abs(actual - goal) <= math.radians(0.5):
                return actual, encoder()
            else:
                window.clear()

            step = math.copysign(min(abs(goal - target), rate * min(now - previous, 0.08)), goal - target)
            target = max(actual - LEAD, min(actual + positive_lead, target + step))
            target = max(origin - span, min(origin + span, target))
            bridge.motor_position(**{field: target}, channel=CHANNEL)
            previous = now
            previous_position = actual
            time.sleep(0.035)
        raise RuntimeError(
            f"{axis} 未在时限内{'确认端点' if direction else '到达回退位置'}，"
            f"起点 {math.degrees(start):.2f}°，实际 {math.degrees(actual):.2f}°，"
            f"命令出力 {feedback['output']:.3f} {feedback['effort_unit']}，"
            f"反馈出力 {feedback['effort']:.3f} {feedback['effort_unit']}"
        )

    endpoints = []
    for direction in (1, -1):
        trial, _ = track(origin + direction * span, direction=direction)
        back, _ = track(trial - direction * BACKOFF)
        if direction * (trial - back) < BACKOFF / 2:
            raise RuntimeError(f"{axis} 无法从疑似端点退开")
        check_goal = max(origin - span, min(origin + span, trial + direction * 2 * BACKOFF))
        endpoint, raw = track(check_goal, direction=direction)
        if abs(endpoint - trial) > math.radians(0.8):
            raise RuntimeError(f"{axis} 两次探测位置不一致")
        track(endpoint - direction * BACKOFF)
        endpoints.append((endpoint, raw))
        print(json.dumps({"axis": axis, "edge": direction, "degrees": math.degrees(endpoint),
                          "encoder": raw}, ensure_ascii=False), flush=True)

    (low, low_raw), (high, high_raw) = sorted(endpoints)
    if high - low < 2 * BACKOFF:
        raise RuntimeError(f"{axis} 探得行程太小，无法确认两端机械限位")
    # 机构已经到过的姿态应当包含在机械行程内，线束阻力或静摩擦也可能形成重复停点。
    tolerance = math.radians(0.8)
    if any(not low - tolerance <= position <= high + tolerance for position in (origin, first["position_rad"])):
        raise RuntimeError(f"{axis} 两个停点没有覆盖已确认可到达的角度")
    midpoint = (high + low) / 2
    track(midpoint)
    return {
        "axis": axis, "min_rad": low, "max_rad": high, "midpoint_rad": midpoint,
        "min_deg": math.degrees(low), "max_deg": math.degrees(high),
        "min_encoder": low_raw, "max_encoder": high_raw,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True, help="独占的 H7 USB CDC 端口")
    parser.add_argument("--axis", choices=AXES, required=True)
    parser.add_argument("--span-deg", type=float, help="从当前角度向每侧搜索的最大角度")
    reference = parser.add_mutually_exclusive_group()
    reference.add_argument("--rehome", action="store_true", help="以启动校准时的姿态重建 H7 的 RAM 零点")
    reference.add_argument("--center-deg", type=float, help="用现有 H7 坐标中已确认能到达的姿态作为搜索中心")
    args = parser.parse_args()
    maximum = AXES[args.axis][-1]
    span = maximum if args.span_deg is None else args.span_deg
    if not 12 <= span <= maximum:
        parser.error(f"搜索跨度需要在 12°～{maximum:g}° 内")

    with Bridge(args.port, timeout=0.25) as bridge:
        if bridge.info()["firmware"] not in ("1.3.6", "1.3.7", "1.3.8", "1.3.9", "1.3.10"):
            raise RuntimeError("校准用于采用 CAN2、偏航 ID4、俯仰 ID2 的 H7 v1.3.6～1.3.10 固件")
        try:
            result = calibrate(bridge, args.axis, span, rehome=args.rehome, center_degrees=args.center_deg)
            print(json.dumps(result, ensure_ascii=False), flush=True)
        finally:
            bridge.motor_stop(channel=CHANNEL)


if __name__ == "__main__":
    main()
