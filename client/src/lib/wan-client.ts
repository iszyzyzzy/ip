import { computed, readonly, ref, shallowRef, watch } from 'vue'
import { DemoSession } from './demo'
import { Standby, dualStatus } from './standby'
import { previewAction, previewDrive, previewTargets, stopPreview } from './command-pose'
import { clientConfig, loadClientConfig } from './settings'
import {
  connectSignal,
  disconnectSignal,
  onSignalMessage,
  onSignalStatus,
  requestSignal,
  sendSignal,
} from './signal'
import type {
  ActionRecord,
  ChassisMode,
  RobotInfo,
  RobotState,
  RemoteError,
  RtcStatsSummary,
  SessionOpened,
  StateSnapshot,
} from './types'

type ConnectionPhase = 'demo' | 'idle' | 'signaling' | 'negotiating' | 'connected' | 'error'

export const demoEnabled = import.meta.env.MODE === 'demo'
const LEASE_TTL_MS = 5000
const RENEW_INTERVAL_MS = 1200
const RPC_TIMEOUT_MS = 5000
const VIDEO_FREEZE_MS = 1200
const VIDEO_RECOVER_MS = 5000
let lastVideoRecovery = 0

const phase = ref<ConnectionPhase>('idle')
const signalOnline = ref(false)
const statusMessage = ref('未连接车辆')
const errorMessage = ref('')

const robots = ref<RobotInfo[]>([])
const activeSid = ref('')
const capabilities = ref<{ audio: boolean, video: boolean, mic: boolean }>({
  audio: false,
  video: false,
  mic: false,
})

const snapshot = shallowRef<StateSnapshot | null>(null)
const state = shallowRef<RobotState | null>(null)
const backendError = shallowRef<RemoteError | null>(null)
const config = shallowRef<Record<string, any> | null>(null)
const configRevision = ref('')
const actions = ref<ActionRecord[]>([])
const sounds = ref<string[]>([])

const epoch = ref('')
const busy = ref(false)
const leaseBusy = ref(false)
const talking = ref(false)
const micAvailable = ref(false)
const remoteVideoStream = shallowRef<MediaStream | null>(null)
const videoDisplayMs = ref<number | null>(null)
const remoteAudioStream = shallowRef<MediaStream | null>(null)
const lastStateAt = ref(0)
const stateExpired = ref(false)
watch(lastStateAt, (at, _, cleanup) => {
  stateExpired.value = false
  if (!at || phase.value === 'demo') return
  const timer = window.setTimeout(() => { stateExpired.value = true }, 2000)
  cleanup(() => clearTimeout(timer))
})
let demo: DemoSession | undefined
const lastVideoFrameAt = ref(0)
const videoFrozen = ref(false)
const rtcStats = ref<RtcStatsSummary>({
  rttMs: null,
  candidateType: '—',
  iceAddress: '',
  videoCodec: '',
  videoFps: null,
  videoWidth: null,
  videoHeight: null,
  bitrateKbps: null,
  videoBufferMs: null,
})

let pc: RTCPeerConnection | null = null
let standby: Standby | undefined
let localAudioStream: MediaStream | null = null
let localAudioTrack: MediaStreamTrack | null = null
let rpcChannel: RTCDataChannel | null = null
const rpcOpen = ref(false)
let driveChannel: RTCDataChannel | null = null
let stateChannel: RTCDataChannel | null = null
let stopChannel: RTCDataChannel | null = null

let sessionGen = 0
let rpcSeq = 0
let armChannel: RTCDataChannel | null = null
let armSeq = 0
let driveSeq = 0
let lastStateSeq = 0
let epochGraceUntil = 0
let renewTimer = 0
let statsTimer = 0
let prevBytesReceived = 0
let prevStatsTime = 0
let prevFramesDecoded = 0

const rpcPending = new Map<number, {
  resolve: (val: any) => void
  reject: (err: Error) => void
  timer: number
  image?: string
}>()

const LEASE_METHODS = new Set([
  'renew',
  'release',
  'targets',
  'run_action',
  'cancel_action',
  'zero_neck',
  'set_capture',
  'set_uplink',
  'set_ai',
  'nav_task',
  'sound_file',
])

const reconnecting = ref(false)
let keepSession = false
let retryTimer = 0
let pathTimer = 0
let retryDelay = 1000
let resumeControl = false

function lostPath(reason: string) {
  const sid = activeSid.value
  if (sid && signalOnline.value) void sendSignal({ type: 'session.close', sid }).catch(() => {})
  if (!reconnecting.value) resumeControl = !!epoch.value
  teardownRtc(reason)
  if (!keepSession || retryTimer) return
  reconnecting.value = true
  statusMessage.value = '切换链路，正在重连…'
  retryTimer = window.setTimeout(() => {
    retryTimer = 0
    if (keepSession) void connect(true)
  }, retryDelay)
  retryDelay = Math.min(retryDelay * 2, 8000)
}

let bridgeBound = false
function ensureSignalBridge() {
  if (bridgeBound) return
  bridgeBound = true
  onSignalStatus(st => {
    if (st.state === 'connected') {
      signalOnline.value = true
    } else {
      signalOnline.value = false
      // 遵循协议：信令断开不拆毁已建立的 WebRTC 会话，仅更新信令提示。
      if (phase.value === 'signaling' || phase.value === 'negotiating') {
        phase.value = 'error'
        errorMessage.value = st.reason || '信令连接断开'
      }
    }
  })

  onSignalMessage(async msg => {
    const type = msg.type
    if (!activeSid.value || msg.sid !== activeSid.value) return
    if (type === 'answer' && pc) {
      if (msg.sdp && typeof msg.sdp === 'object' && 'standby' in msg.sdp) {
        await standby?.answer(msg.sdp)
        return
      }
      try {
        await pc.setRemoteDescription({ type: 'answer', sdp: msg.sdp })
      } catch (err) {
        errorMessage.value = `设置远端 SDP 失败：${String(err)}`
      }
    } else if (type === 'ice' && pc) {
      try {
        await pc.addIceCandidate(msg.candidate ?? null)
      } catch {
        // 忽略偶发迟到的候选。
      }
    } else if (type === 'session.closed') {
      const reason = msg.reason || '远程会话已结束'
      lostPath(`会话已关闭（${reason}）`)
    }
  })
}

function rejectAllPending(reason: string) {
  for (const waiter of rpcPending.values()) {
    clearTimeout(waiter.timer)
    waiter.reject(new Error(reason))
  }
  rpcPending.clear()
}

let micSender: RTCRtpSender | null = null

async function selectMicrophone(deviceId: string) {
  const sender = micSender
  if (!sender) return
  const stream = await navigator.mediaDevices.getUserMedia({ audio: {
    deviceId: deviceId ? { exact: deviceId } : undefined,
    channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true,
  } })
  const track = stream.getAudioTracks()[0]!
  track.enabled = false
  try {
    if (sender !== micSender) return
    await sender.replaceTrack(track)
    if (sender !== micSender) return
    track.enabled = talking.value
    localAudioStream?.getTracks().forEach(t => t.stop())
    localAudioStream = stream
    localAudioTrack = track
    micAvailable.value = true
  } finally {
    if (localAudioStream !== stream) track.stop()
  }
}

function stopLocalMic() {
  if (localAudioTrack) {
    localAudioTrack.enabled = false
  }
  localAudioStream?.getTracks().forEach(t => t.stop())
  localAudioStream = null
  localAudioTrack = null
  micAvailable.value = false
  talking.value = false
}

function clearLeaseState() {
  clearInterval(renewTimer)
  renewTimer = 0
  epoch.value = ''
  driveSeq = 0
  if (talking.value) {
    talking.value = false
    if (localAudioTrack) localAudioTrack.enabled = false
  }
}

function teardownRtc(reason = '已断开连接') {
  standby?.close()
  standby = undefined
  stopPreview(true)
  clearTimeout(pathTimer)
  ++talkGeneration
  talkHolds.clear()
  sessionGen++
  clearLeaseState()
  clearInterval(statsTimer)
  statsTimer = 0
  rejectAllPending(reason)

  try { rpcChannel?.close() } catch { /* ignore */ }
  try { driveChannel?.close() } catch { /* ignore */ }
  try { stateChannel?.close() } catch { /* ignore */ }
  try { stopChannel?.close() } catch { /* ignore */ }
  rpcChannel = null
  rpcOpen.value = false
  armChannel?.close()
  armChannel = null
  driveChannel = null
  stateChannel = null
  stopChannel = null

  try { pc?.close() } catch { /* ignore */ }
  pc = null

  micSender = null
  stopLocalMic()
  remoteVideoStream.value = null
  remoteAudioStream.value = null
  activeSid.value = ''
  snapshot.value = null
  state.value = null
  lastStateAt.value = 0
  config.value = null
  configRevision.value = ''
  actions.value = []
  sounds.value = []
  backendError.value = null
  lastStateSeq = 0
  lastVideoFrameAt.value = 0
  videoFrozen.value = false
  rtcStats.value = {
    rttMs: null,
    candidateType: '—',
    iceAddress: '',
    videoCodec: '',
    videoFps: null,
    videoWidth: null,
    videoHeight: null,
    bitrateKbps: null,
    videoBufferMs: null,
  }
  phase.value = 'idle'
  statusMessage.value = reason
}

function handleChannelMessage(raw: string) {
  let msg: any
  try {
    msg = JSON.parse(raw)
  } catch {
    return
  }
  if (msg.type === 'map_chunk') {
    const waiter = rpcPending.get(msg.id)
    if (waiter) waiter.image = (waiter.image ?? '') + msg.data
    return
  }
  if (msg.type === 'reply' && typeof msg.id === 'number') {
    const waiter = rpcPending.get(msg.id)
    if (!waiter) return
    rpcPending.delete(msg.id)
    clearTimeout(waiter.timer)
    if (msg.error) {
      const text = msg.error.message || msg.error.code || '请求失败'
      waiter.reject(new Error(`${msg.error.code ? msg.error.code + ': ' : ''}${text}`))
    } else {
      if (waiter.image && waiter.image.length !== msg.result.length) waiter.reject(new Error('地图传输不完整'))
      else if (waiter.image && msg.result.format === 'archive') {
        waiter.resolve({ name: msg.result.name, base64: waiter.image })
      } else if (waiter.image && msg.result.format === 'json') {
        try { waiter.resolve(JSON.parse(waiter.image)) }
        catch { waiter.reject(new Error('地图数据解析失败')) }
      } else waiter.resolve(waiter.image ?? msg.result)
    }
  }
}

function startStatsPolling(gen: number) {
  clearInterval(statsTimer)
  prevBytesReceived = 0
  prevStatsTime = 0
  prevFramesDecoded = 0
  let lastBuffer: { delay: number, frames: number } | undefined
  let lastPeer: RTCPeerConnection | undefined
  let liveSince = 0
  let reading = false

  function checkVideo() {
    // 拔线后数据通道可能先恢复，不能用遥测心跳代替视频解码进度。
    const now = Date.now()
    const video = snapshot.value?.video
    if (capabilities.value.video && (video === 'live' || video === 'starting')) {
      liveSince ||= now
      const stalled = now - Math.max(liveSince, lastVideoFrameAt.value)
      videoFrozen.value = stalled >= VIDEO_FREEZE_MS
      const deadline = video === 'starting' ? 9000 : VIDEO_RECOVER_MS
      if (stalled >= deadline &&
          now - lastVideoRecovery > 12000 && !busy.value) {
        lastVideoRecovery = now
        lostPath('图传超时，重新建立音视频会话')
        return
      }
    } else {
      liveSince = 0
      videoFrozen.value = false
    }
  }

  statsTimer = window.setInterval(async () => {
    if (gen !== sessionGen || !pc || !keepSession) return
    if (reading) return checkVideo()
    reading = true
    try {
      const source = standby?.videoPeer() ?? pc
      if (lastPeer !== source) {
        lastPeer = source
        prevStatsTime = prevFramesDecoded = 0
        lastBuffer = undefined
      }
      const report = await source.getStats()
      if (gen !== sessionGen || !keepSession) return
      let rttMs: number | null = null
      let candidateType = '—'
      let videoFps: number | null = null
      let videoWidth: number | null = null
      let videoHeight: number | null = null
      let bitrateKbps: number | null = null
      let videoBufferMs: number | null = null
      let iceAddress = ''
      let videoTransportId = ''
      let videoCodec = ''
      let selectedPairId = ''

      report.forEach((stat: any) => {
        if (stat.type === 'transport' && stat.selectedCandidatePairId) {
          selectedPairId = stat.selectedCandidatePairId
        }
        if (stat.type === 'inbound-rtp' && stat.kind === 'video') {
          videoTransportId = stat.transportId
          videoCodec = report.get(stat.codecId)?.mimeType?.split('/')[1]?.toUpperCase() ?? ''
          const delay = stat.jitterBufferDelay
          const frames = stat.jitterBufferEmittedCount
          if (Number.isFinite(delay) && Number.isFinite(frames)) {
            if (lastBuffer && frames > lastBuffer.frames && delay >= lastBuffer.delay) {
              videoBufferMs = Math.round(1000 * (delay - lastBuffer.delay) / (frames - lastBuffer.frames))
            }
            lastBuffer = { delay, frames }
          }
          if (typeof stat.framesPerSecond === 'number') {
            videoFps = Math.round(stat.framesPerSecond)
          }
          if (typeof stat.frameWidth === 'number') videoWidth = stat.frameWidth
          if (typeof stat.frameHeight === 'number') videoHeight = stat.frameHeight
          if (typeof stat.framesDecoded === 'number' && stat.framesDecoded !== prevFramesDecoded) {
            prevFramesDecoded = stat.framesDecoded
            if (source === pc) standby?.mainFrame()
            lastVideoFrameAt.value = Date.now()
          }
          if (typeof stat.bytesReceived === 'number' && typeof stat.timestamp === 'number') {
            if (prevStatsTime > 0 && stat.timestamp > prevStatsTime) {
              const dt = (stat.timestamp - prevStatsTime) / 1000
              bitrateKbps = Math.round(((stat.bytesReceived - prevBytesReceived) * 8) / dt / 1000)
            }
            prevBytesReceived = stat.bytesReceived
            prevStatsTime = stat.timestamp
          }
        }
      })

      // 多网卡切换时可能同时存在多组 nominated，只有 transport 能确定实际路径。
      const pair = report.get(videoTransportId ? report.get(videoTransportId)?.selectedCandidatePairId : selectedPairId)
      if (pair) {
        if (typeof pair.currentRoundTripTime === 'number') {
          rttMs = Math.round(pair.currentRoundTripTime * 1000)
        }
        const local = report.get(pair.localCandidateId)
        const remote = report.get(pair.remoteCandidateId)
        if (local && remote) {
          const relay = [local.candidateType, remote.candidateType].includes('relay')
          candidateType = relay ? 'relay' : 'direct'
          iceAddress = remote.address || remote.ip || ''
        }
      }
      rtcStats.value = { rttMs, candidateType, iceAddress, videoCodec, videoFps, videoWidth, videoHeight, bitrateKbps, videoBufferMs }
    } catch {
      // 忽略统计读取瞬时异常。
    } finally {
      reading = false
      // 同一轮刚恢复的帧应先计入，否则弱网卡顿结束时反而会拆掉会话。
      if (gen === sessionGen && keepSession) checkVideo()
    }
  }, 250)
}

async function rpc<T = any>(
  method: string,
  params: Record<string, unknown> = {},
  channelOverride?: RTCDataChannel | null,
): Promise<T> {
  if (demo) {
    if (LEASE_METHODS.has(method) && !epoch.value && method !== 'release') throw new Error('请先取得演示控制权')
    const result = demo.call(method, params)
    demo.sync()
    return result
  }
  const ch = channelOverride ?? standby?.channel('rpc', rpcChannel) ?? rpcChannel
  if (!ch || ch.readyState !== 'open') {
    throw new Error('控制通道未就绪')
  }
  const payload: Record<string, unknown> = { ...params }
  if (LEASE_METHODS.has(method) && payload.epoch === undefined) {
    if (!epoch.value) throw new Error('尚未取得机器人控制权')
    payload.epoch = epoch.value
  }
  const id = ++rpcSeq
  return new Promise<T>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      rpcPending.delete(id)
      reject(new Error(`命令 ${method} 超时`))
    }, method === 'nav_query' && params.op === 'export' ? 120_000 : RPC_TIMEOUT_MS)
    rpcPending.set(id, {
      resolve: value => {
        if (method === 'update_config') clearLeaseState()
        resolve(value)
      },
      reject,
      timer,
    })
    try {
      ch.send(JSON.stringify({ id, method, params: payload }))
    } catch (err) {
      if (rpcPending.delete(id)) {
        clearTimeout(timer)
        reject(new Error(`发送 ${method} 失败：${String(err)}`))
      }
    }
  })
}

async function refreshMetadata() {
  if (!rpcChannel || rpcChannel.readyState !== 'open') return
  await Promise.all([loadConfig(), loadActions(), loadSounds()]).catch(() => {})
}

async function loadConfig() {
  try {
    const res = await rpc<{ config: Record<string, any>, revision: string }>('get_config')
    config.value = res.config
    configRevision.value = res.revision
  } catch (err) {
    errorMessage.value = String((err as Error).message || err)
  }
}

async function loadActions() {
  try {
    const res = await rpc<{ actions: ActionRecord[] }>('list_actions')
    actions.value = res.actions ?? []
  } catch (err) {
    errorMessage.value = String((err as Error).message || err)
  }
}

async function loadSounds() {
  try {
    const res = await rpc<{ names: string[] }>('list_sounds')
    sounds.value = res.names ?? []
  } catch {
    // 音库接口失败时不阻断主流程。
  }
}

async function refreshRobots() {
  if (demo) return []
  await loadClientConfig()
  ensureSignalBridge()
  if (!signalOnline.value) {
    await connectSignal(clientConfig.signal_url, clientConfig.operator_token)
  }
  const res = await requestSignal<{ robots: RobotInfo[] }>({ type: 'robots.list' })
  robots.value = res.robots ?? []
  return robots.value
}

async function connect(retry = false) {
  if (demo || busy.value) return
  if (!retry) {
    clearTimeout(retryTimer)
    retryTimer = 0
    lastVideoRecovery = 0
    reconnecting.value = false
    resumeControl = true
  }
  busy.value = true
  errorMessage.value = ''
  try {
    await loadClientConfig()
    ensureSignalBridge()
    teardownRtc('正在重新建立连接…')
    const gen = ++sessionGen

    phase.value = 'signaling'
    statusMessage.value = '正在连接公网信令…'
    await connectSignal(clientConfig.signal_url, clientConfig.operator_token)
    if (gen !== sessionGen) return

    const listResp = await requestSignal<{ robots: RobotInfo[] }>({ type: 'robots.list' })
    robots.value = listResp.robots ?? []
    const target = robots.value.find(r => r.robot_id === clientConfig.robot_id)
    if (target && !target.online) {
      throw new Error(`车辆 ${clientConfig.robot_id} 当前离线`)
    }

    statusMessage.value = '正在申请远程会话…'
    const opened = await requestSignal<SessionOpened>({
      type: 'session.open',
      robot_id: clientConfig.robot_id,
      version: 1,
    })
    if (gen !== sessionGen) return
    activeSid.value = opened.sid
    capabilities.value = {
      audio: !!opened.capabilities?.audio,
      video: !!opened.capabilities?.video,
      mic: !!opened.capabilities?.mic,
    }

    if (retry) pathTimer = window.setTimeout(() => { if (gen === sessionGen) lostPath('协商超时') }, 20000)
    phase.value = 'negotiating'
    statusMessage.value = '正在建立 WebRTC 通道…'
    const peer = new RTCPeerConnection({ iceServers: opened.ice_servers ?? [] })
    pc = peer

    micSender = peer.addTransceiver('audio', { direction: 'sendrecv' }).sender
    try {
      await selectMicrophone(clientConfig.microphone_device_id)
    } catch {
      micAvailable.value = false
    }
    if (gen !== sessionGen) return

    peer.addTransceiver('video', { direction: 'recvonly' })

    rpcChannel = peer.createDataChannel('rpc.v1', { ordered: true })
    armChannel = peer.createDataChannel('arm.v1', { ordered: false, maxRetransmits: 0 })
    driveChannel = peer.createDataChannel('drive.v1', { ordered: false, maxRetransmits: 0 })
    stateChannel = peer.createDataChannel('state.v1', { ordered: false, maxRetransmits: 0 })
    stopChannel = peer.createDataChannel('stop.v1', { ordered: true })

    rpcChannel.onopen = async () => {
      if (gen !== sessionGen) return
      rpcOpen.value = true
      await refreshMetadata()
      if (gen === sessionGen && (!retry || resumeControl)) {
        await acquire(true)
      }
    }
    rpcChannel.onmessage = e => handleChannelMessage(e.data)
    rpcChannel.onclose = () => {
      if (gen !== sessionGen || standby?.available()) return
      rpcOpen.value = false
      if (keepSession) lostPath('遥控通道已断开')
    }
    stopChannel.onmessage = e => handleChannelMessage(e.data)

    const readState = (e: MessageEvent) => {
      if (gen !== sessionGen) return
      let snap: StateSnapshot
      try {
        snap = JSON.parse(e.data)
      } catch {
        return
      }
      if (typeof snap.seq !== 'number' || snap.seq <= lastStateSeq) return
      lastStateSeq = snap.seq
      if (snap.dual) standby?.start()
      const oldConfigRev = state.value?.config_revision
      const previousAction = state.value?.action
      snapshot.value = snap
      state.value = snap.state ?? null
      if (snap.state?.latched && epoch.value && Date.now() > epochGraceUntil) clearLeaseState()
      backendError.value = snap.error ?? null
      lastStateAt.value = Date.now()
      if (snap.state?.latched || snap.state?.fault || (previousAction && !snap.state?.action)) {
        stopPreview()
      } else if (snap.state?.action && previousAction !== snap.state.action) {
        const name = snap.state.action
        if (requestedAction?.name !== name) previewAction(name, actions.value, performance.now())
      }

      if (epoch.value && Date.now() > epochGraceUntil && snap.epoch !== epoch.value) {
        clearLeaseState()
        errorMessage.value = '控制租约已被车端释放或过期'
      }
      if (oldConfigRev && snap.state?.config_revision && oldConfigRev !== snap.state.config_revision) {
        loadConfig()
      }
    }

    stateChannel.onmessage = readState
    standby = new Standby(peer, opened.ice_servers ?? [], {
      read: readState,
      reply: e => { if (gen === sessionGen) handleChannelMessage(e.data) },
      show: stream => { if (gen === sessionGen) remoteVideoStream.value = stream },
      offer: (sdp, id) => sendSignal({ type:'offer', sid:opened.sid, sdp:{standby:sdp, id} }),
      lost: () => { if (gen === sessionGen && keepSession) lostPath('双路连接已断开') },
    })
    peer.ontrack = event => {
      if (gen !== sessionGen) return
      // 兼容车端共用 stream ID 的版本，两个播放器各自只消费一条轨道。
      const stream = new MediaStream([event.track])
      if (event.track.kind === 'video') {
        if ('jitterBufferTarget' in event.receiver) event.receiver.jitterBufferTarget = 0
        standby?.primaryVideo(stream)
      } else if (event.track.kind === 'audio') {
        remoteAudioStream.value = stream
      }
    }

    let offerSent = false
    const iceQueue: (RTCIceCandidateInit | null)[] = []

    peer.onicecandidate = event => {
      if (gen !== sessionGen || !activeSid.value) return
      const candidate = event.candidate ? event.candidate.toJSON() : null
      if (!offerSent) {
        iceQueue.push(candidate)
        return
      }
      sendSignal({
        type: 'ice',
        sid: activeSid.value,
        candidate,
      }).catch(() => {})
    }

    peer.onconnectionstatechange = () => {
      if (gen !== sessionGen) return
      if (peer.connectionState === 'connected') {
        clearTimeout(pathTimer)
        keepSession = true
        reconnecting.value = false
        retryDelay = 1000
        phase.value = 'connected'
        statusMessage.value = `已连接 ${clientConfig.robot_id}`
        startStatsPolling(gen)
      } else if (peer.connectionState === 'disconnected') {
        clearTimeout(pathTimer)
        pathTimer = window.setTimeout(() => {
          if (gen === sessionGen && keepSession && peer.connectionState === 'disconnected' && !standby?.available()) {
            lostPath('链路已中断')
          }
        }, 4500)
      } else if (peer.connectionState === 'failed' || peer.connectionState === 'closed') {
        if (!standby?.available()) lostPath('WebRTC 连接已断开')
      }
    }

    const offer = await peer.createOffer()
    await peer.setLocalDescription(offer)
    await sendSignal({
      type: 'offer',
      sid: opened.sid,
      sdp: peer.localDescription?.sdp ?? offer.sdp,
    })
    offerSent = true
    for (const candidate of iceQueue) {
      if (gen !== sessionGen || !activeSid.value) break
      await sendSignal({
        type: 'ice',
        sid: activeSid.value,
        candidate,
      }).catch(() => {})
    }
  } catch (err) {
    const text = (err as Error).message || String(err)
    if (retry && keepSession) lostPath('等待车辆重新上线')
    else teardownRtc('连接失败')
    phase.value = 'error'
    errorMessage.value = text
  } finally {
    busy.value = false
  }
}

function startDemo() {
  if (!demoEnabled || busy.value || reconnecting.value || activeSid.value || pc || demo) return
  keepSession = false
  teardownRtc('离线演示')
  if (signalOnline.value) void disconnectSignal()
  phase.value = 'demo'
  errorMessage.value = ''
  demo = new DemoSession(snap => {
    snapshot.value = snap
    state.value = snap.state!
    lastStateAt.value = Date.now()
  })
  epoch.value = 'demo'
  demo.sync()
  void loadConfig()
  void loadActions()
  void loadSounds()
}

async function disconnect() {
  if (demo) {
    demo.close()
    demo = undefined
    errorMessage.value = ''
    teardownRtc('未连接车辆')
    return
  }
  keepSession = false
  reconnecting.value = false
  clearTimeout(retryTimer); retryTimer = 0
  clearTimeout(pathTimer)
  const sid = activeSid.value
  if (epoch.value) {
    await release().catch(() => {})
  }
  if (sid && signalOnline.value) {
    await sendSignal({ type: 'session.close', sid }).catch(() => {})
  }
  teardownRtc('已断开连接')
  await disconnectSignal()
}

async function acquire(auto = false) {
  if (epoch.value || leaseBusy.value) return
  if (!auto && (state.value?.devices.chassis?.system?.fault_bits & 0x80) &&
      !window.confirm('请确认两侧硬件急停均已旋起、周围安全。清除底盘急停并在驻车状态下解锁控制？')) return
  leaseBusy.value = true
  if (!auto) errorMessage.value = ''
  try {
    const res = await rpc<{ epoch: string, ttl_ms: number }>('acquire', {
      ttl_ms: LEASE_TTL_MS,
      clear_latch: auto ? false : !!state.value?.latched,
    })
    epoch.value = res.epoch
    if (demo) return
    epochGraceUntil = Date.now() + 800
    driveSeq = 0
    armSeq = 0
    clearInterval(renewTimer)
    let confirmed = 0
    let attempts = 0
    renewTimer = window.setInterval(async () => {
      if (!epoch.value || epoch.value !== res.epoch) return
      const attempt = ++attempts
      try {
        await rpc('renew', { epoch: res.epoch })
        confirmed = Math.max(confirmed, attempt)
      } catch (err) {
        // 切路后新续租已经成功，旧路径的迟到超时不能撤销新确认。
        if (epoch.value !== res.epoch || attempt < confirmed) return
        clearLeaseState()
        errorMessage.value = `控制续租失败：${(err as Error).message}`
      }
    }, RENEW_INTERVAL_MS)
  } catch (err) {
    if (!auto) {
      errorMessage.value = `接管失败：${(err as Error).message}`
    }
  } finally {
    leaseBusy.value = false
  }
}

async function release() {
  const currentEpoch = epoch.value
  if (!currentEpoch) return
  if (talkHolds.size || talking.value) {
    await endTalk().catch(() => {})
  }
  sendDrive({ mode: 'PARK', speed_m_s: 0, steering_rad: 0, yaw_rate_rad_s: 0 })
  clearLeaseState()
  try {
    await rpc('release', { epoch: currentEpoch })
  } catch {
    // 若通道已断，车端租约到期后会自动停止并释放。
  }
}

async function emergencyStop() {
  stopPreview()
  clearLeaseState()
  try {
    await rpc('stop', { latch: true }, standby?.channel('stop', stopChannel) ?? stopChannel)
  } catch (err) {
    errorMessage.value = `急停命令发送失败：${(err as Error).message}`
  }
}

function sendDrive(chassis: {
  mode: ChassisMode
  speed_m_s: number
  steering_rad: number
  yaw_rate_rad_s: number
}) {
  if (snapshot.value?.nav?.active || snapshot.value?.nav?.mapping?.pending || state.value?.teaching_mask) return
  if (demo) return demo.setDrive(chassis)
  const drive = standby?.channel('drive', driveChannel) ?? driveChannel
  if (!epoch.value || drive?.readyState !== 'open') return
  driveSeq += 1
  try {
    drive.send(JSON.stringify({
      epoch: epoch.value,
      seq: driveSeq,
      chassis,
    }))
    previewDrive(chassis.mode, chassis.steering_rad)
  } catch {
    // 不可靠通道允许偶发发送失败，下一帧 20Hz 继续覆盖。
  }
}

async function setTargets(targets: Record<string, unknown>) {
  const result = await rpc('targets', { targets })
  if (!demo) previewTargets(targets, config.value)
  return result
}

let requestedAction: { name: string } | undefined
async function runAction(name: string) {
  if (demo) return rpc('run_action', { name })
  const request = { name }
  requestedAction = request
  const start = performance.now()
  try {
    const result = await rpc('run_action', { name })
    previewAction(name, actions.value, start + (performance.now() - start) / 2)
    return result
  } finally {
    if (requestedAction === request) requestedAction = undefined
  }
}

async function cancelAction() {
  const result = await rpc('cancel_action')
  stopPreview()
  return result
}

const talkHolds = new Set<'key' | 'pointer'>()
let talkGeneration = 0

async function holdTalk(source: 'key' | 'pointer') {
  if (phase.value !== 'connected' || talkHolds.has(source)) return
  talkHolds.add(source)
  if (talkHolds.size > 1) return
  const gen = ++talkGeneration
  try {
    await beginTalk(gen)
  } catch (err) {
    if (gen === talkGeneration) {
      talkHolds.clear()
      errorMessage.value = String((err as Error).message || err)
    }
  }
}

function releaseTalk(source: 'key' | 'pointer') {
  if (talkHolds.delete(source) && !talkHolds.size) void endTalk()
}

async function beginTalk(gen: number) {
  if (!micAvailable.value || !localAudioTrack) {
    throw new Error('本机未检测到可用麦克风权限')
  }
  errorMessage.value = ''
  await rpc('talk.begin', {})
  if (gen !== talkGeneration || !localAudioTrack) return
  localAudioTrack.enabled = true
  talking.value = true
}

async function endTalk() {
  ++talkGeneration
  talkHolds.clear()
  if (localAudioTrack) localAudioTrack.enabled = false
  talking.value = false
  try {
    await rpc('talk.end', {})
  } catch (err) {
    errorMessage.value = `结束喊话提示：${(err as Error).message}`
  }
}

type ArmAngles = [number, number, number, number]

// 动捕接入只需给出关节空间目标。网络阻塞时丢帧，不排队重演轨迹。
function sendArmFrame(frame: { left_arm?: ArmAngles, right_arm?: ArmAngles }) {
  const stream = snapshot.value?.arm_stream
  const arm = standby?.channel('arm', armChannel) ?? armChannel
  if (!epoch.value || !stream || arm?.readyState !== 'open' ||
      arm.bufferedAmount || state.value?.teaching_mask || state.value?.action) return false
  arm.send(JSON.stringify({ ...frame, epoch: epoch.value, seq: ++armSeq, tick: stream.tick }))
  previewTargets({
    left_arm: frame.left_arm && { joint_rad: frame.left_arm, duration_ms: 0 },
    right_arm: frame.right_arm && { joint_rad: frame.right_arm, duration_ms: 0 },
  })
  return true
}

export function useWanClient() {
  return {
    phase: readonly(phase),
    reconnecting: readonly(reconnecting),
    signalOnline: readonly(signalOnline),
    statusMessage: readonly(statusMessage),
    errorMessage,
    robots: readonly(robots),
    activeSid: readonly(activeSid),
    capabilities: readonly(capabilities),
    snapshot: readonly(snapshot),
    mapping: computed(() => {
      const nav = snapshot.value?.nav
      return !!nav?.mapping?.pending.startsWith('map_') || nav?.work?.robotStatus === 2 || nav?.work?.robotMapStatus === 2
    }),
    state: readonly(state),
    backendError: readonly(backendError),
    config: computed(() => config.value),
    configRevision: readonly(configRevision),
    actions: computed(() => actions.value),
    sounds: computed(() => sounds.value),
    epoch: readonly(epoch),
    controlling: computed(() => !!epoch.value),
    online: computed(() => phase.value === 'connected' || (demoEnabled && phase.value === 'demo')),
    rpcReady: computed(() => (phase.value === 'connected' && rpcOpen.value) || (demoEnabled && phase.value === 'demo')),
    dualStatus: readonly(dualStatus),
    demo: computed(() => demoEnabled && phase.value === 'demo'),
    stateExpired: readonly(stateExpired),
    startDemo: demoEnabled ? startDemo : undefined,
    teachDemoJoint: (side: 'left_arm' | 'right_arm', index: number, rad: number) => demo?.teach(side, index, rad),
    busy: computed(() => busy.value || leaseBusy.value),
    talking: readonly(talking),
    openRescueChannel() {
      if (!pc || phase.value !== 'connected') throw new Error('请先连接机器人')
      return pc.createDataChannel('ssh.v1', { ordered: true })
    },
    selectMicrophone,
    micAvailable: readonly(micAvailable),
    remoteVideoStream: readonly(remoteVideoStream),
    videoDisplayMs,
    remoteAudioStream: readonly(remoteAudioStream),
    lastStateAt: readonly(lastStateAt),
    lastVideoFrameAt: readonly(lastVideoFrameAt),
    noteVideoFrame(stream: MediaStream) {
      if (stream === remoteVideoStream.value) lastVideoFrameAt.value = Date.now()
    },
    videoFrozen: readonly(videoFrozen),
    rtcStats: readonly(rtcStats),
    connect,
    disconnect,
    refreshRobots,
    acquire,
    release,
    emergencyStop,
    sendDrive,
    sendArmFrame,
    setTargets,
    runAction,
    cancelAction,
    holdTalk, releaseTalk,
    endTalk,
    rpc,
    loadConfig,
    loadActions,
    loadSounds,
  }
}
