import { computed } from 'vue'
import { useWanClient } from './wan-client'

import { indices } from './joints'

export type Pose = Record<string, number>

export function usePoseFeedback() {
  const wan = useWanClient()
  const pending = computed(() => {
    if (!wan.online.value) return wan.busy.value || wan.reconnecting.value ? '正在连接…' : '未连接车辆'
    if (wan.stateExpired.value) return '姿态反馈超时'
    if (wan.backendError.value || !wan.state.value?.devices) return '等待车辆反馈…'
    if (!wan.config.value || (wan.state.value.config_revision && wan.state.value.config_revision !== wan.configRevision.value)) return '等待车辆配置…'
    return ''
  })
  const devices = computed(() => pending.value ? undefined : wan.state.value?.devices)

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
  return { devices, pose, pending }
}
