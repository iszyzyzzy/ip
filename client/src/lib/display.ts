import type { MediaPhase, MotionCurveType, TalkStatus } from './types'

export const curveLabels: Record<MotionCurveType, string> = {
  SERVO_NATIVE: '舵机默认',
  S_CURVE: '三次 S 曲线',
  S_CURVE_STRONG: '强 S 曲线',
  CUSTOM: '自定义曲线',
}

export const mediaLabels: Record<MediaPhase, string> = {
  inactive: '未启用',
  starting: '启动中',
  live: '正常',
  offline: '离线',
}

export function talkLabel(talk: TalkStatus) {
  switch (talk.phase) {
    case 'idle': return '未喊话'
    case 'accepted': return '喊话通道已开启'
    case 'completed': return '喊话结束'
    case 'offline': return '喊话通道离线'
    case 'failed': return talk.message ? '喊话失败：' + talk.message : '喊话失败'
  }
}

export function operatorLabel(owner: string) {
  return owner === 'wan/desktop' ? '桌面客户端' : owner
}

export function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}
