import { computed, watch } from 'vue'
import { useWanClient } from './wan-client'

import { indices } from './joints'

export type Pose = Record<string, number>

export function usePoseFeedback(rawArms = false) {
  const wan = useWanClient()
  const pending = computed(() => {
    if (!wan.online.value) return wan.busy.value || wan.reconnecting.value ? '正在连接…' : '未连接车辆'
    if (wan.stateExpired.value) return '姿态反馈超时'
    if (wan.backendError.value || !wan.state.value?.devices) return '等待车辆反馈…'
    if (!wan.config.value || (wan.state.value.config_revision && wan.state.value.config_revision !== wan.configRevision.value)) return '等待车辆配置…'
    return ''
  })
  const devices = computed(() => pending.value ? undefined : wan.state.value?.devices)
  // 仅过滤预览，示教采集、标定和控制始终使用车端原始反馈。
  const samples = new Map<string, { angle: number, time: number, candidate?: number }>()
  watch([pending, wan.configRevision], () => samples.clear())

  const feedback = computed(() => {
    const d = devices.value
    const angles: Pose = {}
    const times: Pose = {}
    if (!d) return { angles, times }
    for (const [name, key] of [['yaw', 'gm6020'], ['pitch', 'dm4310']]) {
      const motor = d.neck?.[key]
      if (Number.isFinite(motor?.joint_position_rad) && motor.feedback_age_ms != null && motor.feedback_age_ms <= 500) {
        angles[name] = motor.joint_position_rad
        times[name] = motor.feedback_time
      }
    }
    const waist = d.waist
    if (waist?.online && Number.isFinite(waist.joint_position_rad)) {
      angles.waist = waist.joint_position_rad
      times.waist = waist.feedback_time
    }
    for (const side of ['left_arm', 'right_arm']) {
      for (const i of indices) {
        const j = d[side]?.[i]
        if (!Number.isFinite(j?.position_rad) || j.error) continue
        const key = side + i
        times[key] = j.feedback_time
        if (rawArms) {
          angles[key] = j.position_rad
          continue
        }
        const prev = samples.get(key)
        const angle = j.position_rad
        if (!prev || wan.demo.value || wan.state.value?.action || !Number.isFinite(j.feedback_time)) {
          samples.set(key, { angle, time: j.feedback_time })
        } else if (prev.time !== j.feedback_time) {
          // 静止时偶发约 80 PWM 的坏点；大跳变需下一次独立回包确认方向。
          const delta = angle - prev.angle
          if (Math.abs(delta) < 0.12 || (prev.candidate != null && (prev.candidate - prev.angle) * delta > 0)) {
            samples.set(key, { angle, time: j.feedback_time })
          } else {
            prev.candidate = angle
            prev.time = j.feedback_time
          }
        }
        angles[key] = samples.get(key)!.angle
      }
    }
    // 0x271 顺序为右前、右后、左后、左前，直接用各轮反馈，避免不同驾驶模式的总转角符号差异。
    if (d.chassis?.feedback_age_ms?.wheel_angles <= (wan.config.value?.chassis?.feedback_timeout_ms ?? 300)) {
      for (const i of indices) {
        const angle = d.chassis.wheel_angles?.values?.[i]
        if (Number.isFinite(angle)) angles['wheel' + i] = angle
      }
    }
    return { angles, times }
  })
  const pose = computed(() => feedback.value.angles)
  return { devices, pose, pending, feedback }
}
