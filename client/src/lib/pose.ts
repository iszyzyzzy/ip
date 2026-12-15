import { computed, onUnmounted, ref } from 'vue'
import { useWanClient } from './wan-client'

export type ArmSide = 'left_arm' | 'right_arm'
export interface Joint {
  id: number
  center_pwm: number
  direction: number
  pwm_per_rad: number
  min_rad: number
  max_rad: number
}

export function toRadians(j: Joint, pwm: number) {
  return (pwm - j.center_pwm) / (j.direction * j.pwm_per_rad)
}

export function toPwm(j: Joint, rad: number) {
  return Math.round(j.center_pwm + j.direction * rad * j.pwm_per_rad)
}

export function pwmLimits(j: Joint) {
  const a = toPwm(j, j.min_rad)
  const b = toPwm(j, j.max_rad)
  return { low: Math.min(a, b), high: Math.max(a, b) }
}

export const indices = [0, 1, 2, 3] as const

// 离线试摆采用 270° 舵机的标称行程，不用于下发。
export const previewJoints: Joint[] = indices.map(id => ({
  id, center_pwm: 1500, direction: 1, pwm_per_rad: 2000 / (1.5 * Math.PI),
  min_rad: -0.75 * Math.PI, max_rad: 0.75 * Math.PI,
}))

export type Pose = Record<string, number>

export function usePoseFeedback() {
  const wan = useWanClient()
  const now = ref(Date.now())
  const timer = window.setInterval(() => { now.value = Date.now() }, 500)
  onUnmounted(() => clearInterval(timer))

  const devices = computed(() => {
    if (!wan.online.value || wan.backendError.value || now.value - wan.lastStateAt.value > 2000) return
    return wan.state.value?.devices
  })

  const pose = computed(() => {
    const d = devices.value
    const angles: Pose = {}
    if (!d) return angles
    for (const [name, key] of [['yaw', 'gm6020'], ['pitch', 'dm4310']]) {
      const motor = d.neck?.[key]
      if (Number.isFinite(motor?.joint_position_rad) && motor.feedback_age_ms != null && motor.feedback_age_ms <= 500) {
        angles[name] = motor.joint_position_rad
      }
    }
    const waist = d.waist
    if (Number.isFinite(waist?.joint_position_rad) && waist.feedback_age_ms != null &&
        waist.feedback_age_ms <= 100 && waist.fault === '无') {
      angles.waist = waist.joint_position_rad
    }
    for (const side of ['left_arm', 'right_arm']) {
      for (const i of indices) {
        const j = d[side]?.[i]
        if (Number.isFinite(j?.position_rad) && !j.error) angles[side + i] = j.position_rad
      }
    }
    // 0x271 顺序为右前、右后、左后、左前，直接用各轮反馈，避免不同驾驶模式的总转角符号差异。
    if (d.chassis?.feedback_age_ms?.wheel_angles <= (wan.config.value?.chassis?.feedback_timeout_ms ?? 300)) {
      for (const i of indices) {
        const angle = d.chassis.wheel_angles?.values?.[i]
        if (Number.isFinite(angle)) angles['wheel' + i] = angle
      }
    }
    return angles
  })
  return { devices, pose }
}
