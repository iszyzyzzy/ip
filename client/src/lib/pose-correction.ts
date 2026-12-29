import type { Pose } from './pose'

const enter = 20 * Math.PI / 180
const leave = 10 * Math.PI / 180

// 只在收到遥测时采样，动画帧不能把同一份反馈累计多次。
export function createPoseCorrection() {
  const joints = new Map<string, { time: number, count: number, actual: boolean, angle: number }>()

  function update(expected: Pose, measured: Pose, times: Pose) {
    const overrides: Pose = {}
    for (const key of joints.keys()) {
      if (!(key in measured)) joints.delete(key)
    }
    for (const [key, angle] of Object.entries(measured)) {
      const time = times[key]
      // 车轮只有反馈年龄，按已去重的遥测包计数。
      // 装配零位不是指令，刚连车不能据此判断关节受阻。
      if (!Number.isFinite(expected[key]) || (!key.startsWith('wheel') && !Number.isFinite(time))) {
        joints.delete(key)
        continue
      }
      const joint = joints.get(key) ?? { time: -Infinity, count: 0, actual: false, angle }
      if (time == null || time > joint.time) {
        const error = Math.abs(angle - expected[key])
        // 回切阈值更小，避免在临界角度来回跳动。
        const change = joint.actual ? error <= leave : error > enter
        joint.count = change ? joint.count + 1 : 0
        if (joint.count === (joint.actual ? 3 : 5)) {
          joint.actual = !joint.actual
          joint.count = 0
        }
        joint.time = time
        joint.angle = angle
        joints.set(key, joint)
      }
      if (joint.actual) overrides[key] = joint.angle
    }
    return overrides
  }
  return { update, reset: () => joints.clear() }
}
