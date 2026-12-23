import { shallowRef } from 'vue'
import { evalCurveWeight } from './curve-math'
import { indices, toRadians, type Joint } from './joints'
import type { ActionPreset, ActionRecord, ChassisMode, PresetStep } from './types'

type Angles = Record<string, number>
type Targets = ActionPreset['targets'] & {
  servo?: { right_arm: boolean, joint_index: number, position_pwm: number }
}

function angles(target: Targets): Angles {
  const result: Angles = {}
  if (target.neck?.yaw_rad != null) result.yaw = target.neck.yaw_rad
  if (target.neck?.pitch_rad != null) result.pitch = target.neck.pitch_rad
  if (target.waist) result.waist = target.waist.yaw_rad
  for (const side of ['left_arm', 'right_arm'] as const) {
    target[side]?.joint_rad.forEach((rad, i) => { result[side + i] = rad })
  }
  return result
}

// 大屏只展示指令推算值，不能将预览回写给示教、标定或运动控制。
export const commandPose = shallowRef<Angles>({})
let frame = 0
let playing = ''

export function stopPreview(reset = false) {
  cancelAnimationFrame(frame)
  playing = ''
  if (reset) commandPose.value = {}
}

export function previewDrive(mode: ChassisMode, steer: number) {
  const wheels = mode === 'SPIN' ? [0.78, -0.78, 0.78, -0.78] : [steer, steer, steer, steer]
  if (indices.every(i => commandPose.value['wheel' + i] === wheels[i])) return
  const pose = { ...commandPose.value }
  for (const i of indices) pose['wheel' + i] = wheels[i]
  commandPose.value = pose
}

export function previewTargets(target: Targets, config?: Record<string, any> | null) {
  const next = angles(target)
  const servo = target.servo
  if (servo) {
    const side = servo.right_arm ? 'right_arm' : 'left_arm'
    const joint: Joint | undefined = config?.[side]?.joints[servo.joint_index]
    if (joint) next[side + servo.joint_index] = toRadians(joint, servo.position_pwm)
  }
  if (Object.keys(next).length) commandPose.value = { ...commandPose.value, ...next }
}

export function previewAction(name: string, records: ActionRecord[], start: number) {
  if (playing === name) return
  const actions = new Map(records.filter(r => !r.deleted).map(r => [r.action.name, r.action]))
  const action = actions.get(name)
  if (!action) return
  stopPreview()
  playing = name
  const sequence = action.sequence
  const steps: PresetStep[] = sequence?.steps ?? [{ preset: name, hold_ms: 0 }]
  const plan = steps.map(step => {
    const preset = step.preset ? actions.get(step.preset)?.preset : undefined
    return {
      target: angles(preset?.targets ?? {}),
      move: step.move_ms ?? preset?.move_ms ?? 0,
      hold: step.hold_ms ?? 0,
      curve: step.motion_curve ?? sequence?.motion_curve,
      keys: (step.custom_curve ?? sequence?.custom_curve)?.keyframes,
    }
  })
  let from = commandPose.value
  let index = 0
  function sample(now: number) {
    // 用绝对时间追上当前步骤，掉帧或窗口恢复后不重放积压帧。
    while (index < plan.length) {
      const { target, move, hold, curve, keys } = plan[index]!
      const elapsed = now - start
      const weight = move ? evalCurveWeight(curve, keys, elapsed / move) : 1
      const pose = { ...commandPose.value }
      for (const [key, end] of Object.entries(target)) {
        const initial = from[key] ?? 0
        pose[key] = initial + (end - initial) * weight
      }
      commandPose.value = pose
      if (elapsed < move + hold) {
        frame = requestAnimationFrame(sample)
        return
      }
      from = pose
      start += move + hold
      index++
    }
    playing = ''
  }
  sample(performance.now())
}
