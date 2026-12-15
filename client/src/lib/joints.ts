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
