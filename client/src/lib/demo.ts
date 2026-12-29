import defaults from '../../../robotd/default-config.json'
import { DemoMap, demoLaser } from './demo-maps'
import { evalCurveWeight } from './curve-math'
import { previewJoints, toPwm, toRadians, type ArmSide, type Joint } from './joints'
import type { ActionPreset, ActionRecord, ChassisMode, PresetStep, RobotState, StateSnapshot } from './types'

type Targets = ActionPreset['targets']
type Action = ActionRecord['action']
type Drive = { mode: ChassisMode, speed_m_s: number, steering_rad: number, yaw_rate_rad_s: number }
type Point = { x: number, y: number, angle: number }
const chimes = { '欢迎提示': [523, 659, 784], '到达提示': [784, 523] }
const arms = ['left_arm', 'right_arm'] as const
const park: Drive = { mode: 'PARK', speed_m_s: 0, yaw_rate_rad_s: 0, steering_rad: 0 }
const clamp = (x: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, x))
const copy = <T>(v: T): T => JSON.parse(JSON.stringify(v))

function examples(): Action[] {
  function preset(name: string, yaw: number, waist: number, left: number[], right: number[], expression: string): Action {
    return { name, preset: { move_ms: 850, targets: {
      neck: { yaw_rad: yaw, pitch_rad: 0 }, waist: { yaw_rad: waist, duration_ms: 850 },
      left_arm: { joint_rad: left, duration_ms: 850 }, right_arm: { joint_rad: right, duration_ms: 850 },
      eye_expression: expression,
    } } }
  }
  const rest = [0, 0, 0, 0]
  const open = [0.88, 0.48, -0.16, 0]
  return [
    { name: '迎宾演示', sequence: { motion_curve: 'S_CURVE', steps:
      ['挥手问好', '向左引导', '双臂展开', '回到初始'].map(preset => ({ preset, hold_ms: 550 })) } },
    preset('挥手问好', -0.12, 0, rest, [1.1, 0.5, -0.95, 0], 'HAPPY'),
    preset('向左引导', 0.32, 0.46, open, rest, 'NORMAL'),
    preset('双臂展开', 0, 0, open, open, 'EXCITED'),
    preset('回到初始', 0, 0, rest, rest, 'NORMAL'),
  ]
}

// 每次进入都新建会话。只产生本地状态快照，不持有信令、设备或持久化接口。
export class DemoSession {
  private media = { size: '1280x720', fps: 15, mic: 'configured', codec: 'vp8', bitrate_kbps: 0 }
  config = { ...copy(defaults), waist: { axis: { min_rad: -Math.PI / 4, max_rad: Math.PI / 4 } } }
  records: ActionRecord[] = examples().map(action => ({ action, deleted: false, revision: '1' }))
  private audio?: AudioContext
  private revision = 1
  private ai = { url: 'http://localhost:8000/v1/chat/completions', model: 'demo', prompt: '请简短介绍展厅。', tts: 'local', wake_word: '你好机器人', has_key: false,
    speakers: 4, voices: { local: '', xfyun: 'xiaoyan', deepseek: 'stella', doubao: 'multi_female_tuanzi_v3_uranus_bigtts' } }
  private state: RobotState = {
    revision: '0', config_revision: '1', applied_config_revision: '1', simulated: true,
    audio: { volume: 35 }, stopped: false, latched: false, owner: '离线演示', lease_remaining_ms: 0, teaching_mask: 0, action: '', fault: '',
    devices: {
      neck: {}, waist: { online: true, fault: '无', feedback_age_ms: 0, joint_position_rad: 0 },
      eyes: { config: this.config.eyes.settings, expression: 'NORMAL', renderedPose: {} },
      chassis: { ready: true, feedback_age_ms: { wheel_angles: 0 }, wheel_angles: { values: [0,0,0,0] } },
    },
  }
  private pose = { position: { x: 340, y: 220 }, angle: 0 }
  private mapName = '演示展厅'
  private maps = new Map([[this.mapName, new DemoMap()]])
  private newMap = ''
  private trace: Point[] = []
  private remaining: Point[] = []
  private goal?: Point
  private paused = false
  private drive = park
  private seq = 0
  private blinkUntil = 0
  private playback?: (now: number) => boolean
  private last = performance.now()
  private timer: number

  constructor(private publish: (snap: StateSnapshot) => void) {
    this.config.chassis.max_speed_m_s = 1.5
    for (const side of arms) {
      this.config[side].joints = copy(previewJoints)
      this.state.devices[side] = []
      for (let i = 0; i < 4; i++) this.joint(side, i, 0)
    }
    this.neck(0, 0)
    this.timer = window.setInterval(() => this.tick(), 33)
  }
  close() {
    clearInterval(this.timer)
    this.stopAudio()
  }
  private stopAudio() {
    void this.audio?.close()
    this.audio = undefined
  }

  private chime(name: keyof typeof chimes) {
    const ctx = this.audio ??= new AudioContext()
    const volume = this.state.audio!.volume / 100
    chimes[name].forEach((frequency, i) => {
      const note = ctx.createOscillator()
      const gain = ctx.createGain()
      const start = ctx.currentTime + i * 0.16
      note.frequency.value = frequency
      gain.gain.setValueAtTime(0, start)
      gain.gain.linearRampToValueAtTime(volume * 0.16, start + 0.015)
      gain.gain.linearRampToValueAtTime(0, start + 0.3)
      note.connect(gain).connect(ctx.destination)
      note.start(start)
      note.stop(start + 0.3)
    })
  }

  private joint(side: ArmSide, i: number, rad: number) {
    const j: Joint = this.config[side].joints[i]!
    const pwm = toPwm(j, clamp(rad, j.min_rad, j.max_rad))
    this.state.devices[side][i] = { pwm, position_rad: toRadians(j, pwm), error: '' }
  }
  teach(side: ArmSide, i: number, rad: number) {
    if (!this.state.owner || !(this.state.teaching_mask! & (side === 'left_arm' ? 1 : 2))) return
    this.joint(side, i, rad)
    this.sync()
  }
  private neck(yaw: number, pitch: number) {
    const motor = (rad: number) => ({ state: '位置控制', fault: '无', feedback_age_ms: 0,
      target_rad: rad, joint_position_rad: rad })
    this.state.devices.neck = { gm6020: motor(yaw), dm4310: motor(pitch) }
  }
  private capture(include: Record<string, any>, ms: number) {
    const d = this.state.devices
    const targets: Targets = {}
    for (const side of arms) {
      if (include[side]) targets[side] = { joint_rad: d[side].map((j: { position_rad: number }) => j.position_rad), duration_ms: ms }
    }
    if (include.neck) targets.neck = { yaw_rad: d.neck.gm6020.joint_position_rad, pitch_rad: d.neck.dm4310.joint_position_rad }
    if (include.waist) targets.waist = { yaw_rad: d.waist.joint_position_rad, duration_ms: ms }
    if (include.eye_expression) targets.eye_expression = include.eye_expression
    if (!Object.keys(targets).length) throw new Error('请选择采集部位')
    return targets
  }
  private apply(t: Record<string, any>) {
    const d = this.state.devices
    if (this.state.teaching_mask && (t.servo || t.neck || t.waist)) throw new Error('请先恢复保持')
    if (t.neck) this.neck(t.neck.yaw_rad, t.neck.pitch_rad)
    if (t.waist) d.waist.joint_position_rad = t.waist.yaw_rad
    if (t.servo) {
      const side = t.servo.right_arm ? 'right_arm' : 'left_arm'
      const i = t.servo.joint_index
      this.joint(side, i, toRadians(this.config[side].joints[i]!, t.servo.position_pwm))
    }
    if (t.eyes) {
      const e = t.eyes.left
      const eye = { gazeX: e.gaze_x, gazeY: e.gaze_y, openness: 1 }
      d.eyes.renderedPose = { left: eye, right: eye }
    }
    if (t.blink) {
      for (const side of ['left', 'right']) if (t.blink[side]) {
        d.eyes.renderedPose[side] = { ...d.eyes.renderedPose[side], openness: 0 }
      }
      this.blinkUntil = performance.now() + 190
    }
  }

  private find(name: string) {
    const item = this.records.find(r => !r.deleted && r.action.name === name)
    if (!item) throw new Error('找不到动作：' + name)
    return item.action
  }
  private play(name: string) {
    if (this.state.teaching_mask || this.goal || this.playback) throw new Error('请先结束示教、导航或当前动作')
    const action = this.find(name)
    const seq = action.sequence
    const steps: PresetStep[] = seq?.steps ?? [{ preset: name, hold_ms: 0 }]
    const plan = steps.map(step => {
      const preset = step.preset ? this.find(step.preset).preset : undefined
      const ms = step.move_ms ?? preset?.move_ms ?? 0
      return { step, targets: preset?.targets, ms }
    })
    this.state.action = name
    this.drive = park
    let start = performance.now()
    let from: Targets | undefined
    let index = 0
    this.playback = now => {
      const segment = plan[index]
      if (!segment) return false
      const { step, targets, ms } = segment
      const eyes = this.state.devices.eyes
      if (!from) {
        from = targets ? this.capture(targets, ms) : {}
        if (step.event?.sound) this.chime(step.event.sound as keyof typeof chimes)
        eyes.expression = targets?.eye_expression ?? step.event?.eye_expression ?? eyes.expression
      }
      const t = ms ? Math.min(1, (now - start) / ms) : 1
      const weight = evalCurveWeight(step.motion_curve ?? seq?.motion_curve,
        (step.custom_curve ?? seq?.custom_curve)?.keyframes, t)
      const mix = (a: number, b: number) => a + (b - a) * weight
      if (targets?.neck) this.neck(mix(from.neck!.yaw_rad!, targets.neck.yaw_rad!),
        mix(from.neck!.pitch_rad!, targets.neck.pitch_rad!))
      if (targets?.waist) this.state.devices.waist.joint_position_rad = mix(from.waist!.yaw_rad, targets.waist.yaw_rad)
      for (const side of arms) {
        const initial = from[side]
        if (initial) targets?.[side]?.joint_rad.forEach((rad, i) => this.joint(side, i, mix(initial.joint_rad[i], rad)))
      }
      if (now - start >= ms + step.hold_ms) {
        index++
        start = now
        from = undefined
      }
      return index < plan.length
    }
  }
  private stop() {
    this.playback = undefined
    this.state.action = ''
    this.drive = park
    this.goal = undefined
    this.remaining = []
    this.paused = false
  }
  setDrive(command: Drive) {
    if (!this.state.owner || this.state.teaching_mask || this.goal || this.playback) return
    this.drive = command
    this.sync()
  }
  private tick() {
    const now = performance.now()
    const dt = Math.min(0.1, (now - this.last) / 1000)
    this.last = now
    if (!this.playback && (!this.goal || this.paused) && !this.blinkUntil &&
        !this.drive.speed_m_s && !this.drive.yaw_rate_rad_s) return
    if (this.playback && !this.playback(now)) this.stop()
    if (this.blinkUntil && now >= this.blinkUntil) {
      const eyes = this.state.devices.eyes.renderedPose
      for (const side of ['left','right']) if (eyes[side]) eyes[side].openness = 1
      this.blinkUntil = 0
    }
    const p = this.pose.position
    if (this.goal && !this.paused) {
      const dx = this.goal.x - p.x, dy = this.goal.y - p.y
      const distance = Math.hypot(dx, dy)
      if (distance <= dt * 90) {
        this.pose.angle = this.goal.angle
        p.x = this.goal.x
        p.y = this.goal.y
        this.goal = this.remaining.shift()
      } else {
        p.x += dx * dt * 90 / distance
        p.y += dy * dt * 90 / distance
        this.pose.angle = Math.atan2(dy, dx) * 180 / Math.PI
      }
    } else if (!this.goal) {
      const { mode, speed_m_s: speed, yaw_rate_rad_s: yaw, steering_rad: steer } = this.drive
      this.pose.angle -= (mode === 'ACKERMANN' ? speed * Math.tan(steer) / 0.5 : yaw) * dt * 180 / Math.PI
      const angle = this.pose.angle * Math.PI / 180 - (mode === 'CRAB' ? steer : 0)
      p.x = clamp(p.x + Math.cos(angle) * speed * dt * 120, 12, 668)
      p.y = clamp(p.y + Math.sin(angle) * speed * dt * 120, 12, 428)
    }
    this.sync()
  }
  sync() {
    const c = this.state.devices.chassis
    const { mode, speed_m_s, yaw_rate_rad_s, steering_rad } = this.drive
    c.mode = { mode: ['ACKERMANN','CRAB','SPIN','PARK'].indexOf(mode), switching: false }
    c.motion = { speed_m_s, yaw_rate_rad_s, steering_rad }
    c.wheel_angles.values = mode === 'SPIN' ? [0.78,-0.78,0.78,-0.78]
      : [steering_rad, steering_rad, steering_rad, steering_rad]
    if (this.newMap) {
      const prev = this.trace.at(-1)
      const { x, y } = this.pose.position
      if (!prev || Math.hypot(x - prev.x, y - prev.y) >= 3) this.trace.push({ x, y, angle: this.pose.angle })
    }
    const status = this.newMap ? '建图中' : this.paused ? '已暂停' : this.goal ? '导航中' : '定位就绪'
    this.state.revision = String(++this.seq)
    this.publish({ seq: this.seq, epoch: this.state.owner ? 'demo' : '', dropped_drive: 0,
      video: 'inactive', mic: 'inactive', talk: { phase: 'idle' }, state: copy(this.state),
      nav: { connected: true, tools: true, active: !!this.goal, pose: copy(this.pose),
        mapping: { pending: '', message: '' },
        work: { mapName: this.newMap || this.mapName, robotMapStatus: this.newMap ? 2 : 1, robotNavDetailStatusText: status, robotNavActionStatusText: status } } })
  }
  call(method: string, p: Record<string, any>): any {
    const s = this.state
    switch (method) {
      case 'get_config': return { config: copy(this.config), revision: s.config_revision }
      case 'get_capture': return copy(this.media)
      case 'set_capture':
        this.media = { ...this.media, ...p }
        return copy(this.media)
      case 'list_actions': return { actions: copy(this.records) }
      case 'list_sounds': return { names: Object.keys(chimes) }
      case 'speaker':
        if (p.volume != null) s.audio!.volume = p.volume
        if (p.sound) this.chime(p.sound)
        return {}
      case 'get_ai': return copy(this.ai)
      case 'set_ai':
        this.ai = { ...p.settings, key: undefined, has_key: false }
        return copy(this.ai)
      case 'update_config':
        this.config = copy(p.config)
        for (const side of arms) {
          s.devices[side].forEach((j: { pwm: number, position_rad: number }, i: number) => {
            j.position_rad = toRadians(this.config[side].joints[i]!, j.pwm)
          })
        }
        break
      case 'update_eyes':
        s.devices.eyes.config = copy(p.settings)
        if (!p.save) return {}
        this.config.eyes.settings = copy(p.settings)
        break
      case 'stop':
      case 'release':
        this.stopAudio()
        this.stop()
        s.owner = ''
        s.latched = method === 'stop'
        s.stopped = true
        return {}
      case 'acquire':
        s.owner = '离线演示'
        s.stopped = s.latched = false
        return { epoch: 'demo' }
      case 'targets':
        if (this.playback) throw new Error('请先取消当前动作')
        if (p.teaching) {
          if (this.goal) throw new Error('请先停止导航')
          const bit = p.teaching.right_arm ? 2 : 1
          this.drive = park
          s.teaching_mask = p.teaching.free ? s.teaching_mask! | bit : s.teaching_mask! & ~bit
        } else this.apply(p.targets)
        return {}
      case 'zero_neck': this.neck(0, 0); return {}
      case 'run_action': this.play(p.name); return {}
      case 'cancel_action': this.stopAudio(); this.stop(); return {}
      case 'delete_action':
      case 'capture_preset':
      case 'put_action': {
        const name = p.action?.name ?? p.name
        const old = this.records.find(r => r.action.name === name)
        if ((old?.revision ?? '0') !== p.expected_revision) throw new Error('动作已修改，请刷新')
        const deleted = method === 'delete_action'
        if (deleted && this.records.some(r => !r.deleted && r.action.sequence?.steps.some(step => step.preset === name))) {
          throw new Error('请先移除序列中对该动作的引用')
        }
        const action: Action = deleted ? { name } : p.action ?? {
          name, preset: { move_ms: p.move_ms, targets: this.capture(p, p.move_ms) },
        }
        const record = { action: copy(action), deleted, revision: String(++this.revision) }
        if (old) this.records[this.records.indexOf(old)] = record
        else this.records.push(record)
        return copy(record)
      }
      case 'nav_query': {
        if (p.op === 'maps') return Array.from(this.maps, ([name, m]) => ({ name, width: 680, height: 440, trace:m.trace, erased:m.erased }))
        if (p.op === 'live_image') return copy(this.trace)
        if (p.op === 'laser') return demoLaser(this.pose.position.x, this.pose.position.y, this.pose.angle)
        const m = this.maps.get(p.map)!
        if (p.op === 'export') return { format:'ip-demo-1', name:p.map, ...copy(m) }
        if (p.op === 'points' || p.op === 'walls' || p.op === 'routes' || p.op === 'roads') return copy(m[p.op as 'points' | 'walls' | 'routes' | 'roads'])
        throw new Error('仅支持演示地图')
      }
      case 'nav_task':
        if (p.op === 'import') {
          const m = DemoMap.load(p.demo)
          let name = p.demo.name
          while (this.maps.has(name)) name += ' 副本'
          this.maps.set(name, m)
          return { name }
        }
        if (p.op === 'clear_cost') return {}
        if (p.op === 'erase' || /^(wall|point|route|road)_/.test(p.op)) {
          this.maps.get(p.map)!.edit(copy(p))
          return {}
        }
        if (s.teaching_mask || this.playback) throw new Error('请先结束示教或动作')
        this.drive = park
        this.paused = p.op === 'pause'
        if (p.op === 'stop') this.stop()
        if (p.op === 'map_start') {
          this.trace = []
          this.newMap = p.map
        }
        if (p.op === 'map_save' || p.op === 'map_discard') {
          if (p.op === 'map_save') {
            const m = new DemoMap()
            m.trace = this.trace
            this.maps.set(this.newMap, m)
            this.mapName = this.newMap
          }
          this.newMap = ''
          this.trace = []
        }
        if (p.op === 'switch') this.mapName = p.map
        const map = this.maps.get(this.mapName)!
        if (p.op === 'init') this.pose = { position: { x: p.x, y: p.y }, angle: p.angle }
        if (p.op === 'trail' || p.op === 'route') {
          this.remaining = p.op === 'route' ? map.route(p.id) : [...map.trace]
          this.goal = this.remaining.shift()
        }
        if (p.op === 'goal' || p.op === 'point') {
          const dest = { x: p.x, y: p.y, angle: p.angle }
          const { x, y } = this.pose.position
          this.remaining = p.road ? map.viaRoad([x, y], dest) : [dest]
          this.goal = this.remaining.shift()
        }
        return {}
      default: throw new Error('此功能需要连接真车')
    }
    s.applied_config_revision = s.config_revision = String(++this.revision)
    return { revision: s.config_revision }
  }
}
