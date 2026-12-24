import { ref } from 'vue'

export const dualStatus = ref('')
type Route = 'rpc' | 'stop' | 'drive' | 'arm'
type Hooks = {
  offer: (sdp: string, id: string) => Promise<void>
  read: (e: MessageEvent) => void
  reply: (e: MessageEvent) => void
  show: (stream: MediaStream) => void
  lost: () => void
}

class Pulse {
  at = 0
  rtt = Infinity
  channel: RTCDataChannel
  constructor(peer: RTCPeerConnection) {
    const ch = peer.createDataChannel('pulse.v1', { ordered: false, maxRetransmits: 0 })
    ch.binaryType = 'arraybuffer'
    ch.onmessage = event => {
      const sent = Number(new TextDecoder().decode(event.data).slice(2))
      if (sent > this.at) {
        this.at = sent
        this.rtt = performance.now() - sent
      }
    }
    this.channel = ch
  }
  ping(active: boolean, now: number) {
    if (this.channel.readyState === 'open' && !this.channel.bufferedAmount)
      this.channel.send((active ? '1:' : '0:') + now.toFixed(1))
  }
  fresh(now: number) { return this.at > 0 && now - this.at < 500 }
}

// 备用路径只传图像、遥测和控制，共用主会话的租约，不重复采集音视频。
export class Standby {
  private main: Pulse
  private backup?: {
    pc: RTCPeerConnection, pulse: Pulse, id: string, device: string, started: number,
    channels: Record<Route, RTCDataChannel>, stream?: MediaStream
  }
  private timer = 0
  private retryAt = 0
  private hotUntil = 0
  private controlBackup = false
  private videoBackup = false
  private lastMainFrame = 0
  private lastBackupFrame = 0
  private primaryStream?: MediaStream
  private monitor = document.createElement('video')
  private closed = false

  constructor(private primary: RTCPeerConnection, private servers: RTCIceServer[], private hooks: Hooks) {
    this.main = new Pulse(primary)
    this.monitor.muted = true
    this.monitor.playsInline = true
  }

  start() {
    if (this.timer || this.closed) return
    this.timer = window.setInterval(() => this.tick(), 125)
  }

  private async prepare() {
    const pc = new RTCPeerConnection({iceServers: this.servers})
    const id = crypto.randomUUID()
    const lossy = {ordered: false, maxRetransmits: 0}
    const channels = {
      rpc: pc.createDataChannel('rpc.v1'), stop: pc.createDataChannel('stop.v1'),
      drive: pc.createDataChannel('drive.v1', lossy), arm: pc.createDataChannel('arm.v1', lossy),
    }
    this.backup = {pc, channels, id, pulse: new Pulse(pc), device: '', started: performance.now()}
    channels.rpc.onmessage = channels.stop.onmessage = this.hooks.reply
    pc.createDataChannel('state.v1', lossy).onmessage = this.hooks.read
    pc.addTransceiver('video', {direction: 'recvonly'})
    pc.ontrack = event => {
      if (this.backup?.pc !== pc || event.track.kind !== 'video') return
      if ('jitterBufferTarget' in event.receiver) event.receiver.jitterBufferTarget = 0
      this.backup.stream = new MediaStream([event.track])
      this.observe(this.backup.stream, true)
    }
    // 一次发完备用候选，避免迟到的 ICE 被投递给主路。
    await pc.setLocalDescription(await pc.createOffer())
    if (pc.iceGatheringState !== 'complete') await new Promise<void>(resolve => {
      const timer = window.setTimeout(resolve, 3500)
      pc.onicegatheringstatechange = () => {
        if (pc.iceGatheringState === 'complete') { clearTimeout(timer); resolve() }
      }
    })
    if (this.backup?.pc === pc) await this.hooks.offer(pc.localDescription!.sdp, id)
  }

  async answer(data: {id: string, standby: string | null, device: string}) {
    const b = this.backup
    if (!b || b.id !== data.id) return
    if (!data.standby) return this.drop()
    b.device = data.device === 'usb0' ? '4G' : 'Wi-Fi'
    try { await b.pc.setRemoteDescription({type:'answer', sdp:data.standby}) }
    catch { if (b === this.backup) this.drop() }
  }

  primaryVideo(stream: MediaStream) {
    this.primaryStream = stream
    this.lastMainFrame = performance.now()
    if (!this.videoBackup) this.hooks.show(stream)
  }
  mainFrame() { this.lastMainFrame = performance.now() }
  videoPeer() { return this.videoBackup ? this.backup?.pc : this.primary }

  // 未显示的流也要等到真实解码帧再切换，不能把 ontrack 当作有画面。
  private observe(stream: MediaStream, secondary: boolean) {
    const video = this.monitor
    video.srcObject = stream
    const frame = () => {
      if (video.srcObject !== stream) return
      if (secondary) this.lastBackupFrame = performance.now()
      else this.mainFrame()
      video.requestVideoFrameCallback(frame)
    }
    video.requestVideoFrameCallback(frame)
    void video.play().catch(() => {})
  }

  private switchVideo(useBackup: boolean) {
    if (useBackup === this.videoBackup) return
    const next = useBackup ? this.backup?.stream : this.primaryStream
    if (!next) return
    this.videoBackup = useBackup
    this.hooks.show(next)
    const idle = useBackup ? this.primaryStream : this.backup?.stream
    if (idle) this.observe(idle, !useBackup)
  }

  available() {
    const b = this.backup
    return !!b && b.channels.rpc.readyState === 'open' && b.pulse.fresh(performance.now())
  }
  channel(name: Route, main: RTCDataChannel | null) {
    const other = this.backup?.channels[name]
    return (this.controlBackup || main?.readyState !== 'open') && other?.readyState === 'open' ? other : main
  }

  private tick() {
    const now = performance.now()
    this.main.ping(false, now)
    const b = this.backup
    if (!b) {
      if (now >= this.retryAt && this.main.fresh(now))
        void this.prepare().catch(() => this.drop())
      return
    }
    const age = now - this.main.at
    const videoStall = this.lastMainFrame && now - this.lastMainFrame > 420
    const weak = age > 330 || this.main.rtt > 170 || videoStall || this.primary.connectionState !== 'connected'
    if (weak) this.hotUntil = now + 8000
    const hot = now < this.hotUntil
    b.pulse.ping(hot, now)
    if (!this.available()) {
      this.controlBackup = false
      this.switchVideo(false)
      dualStatus.value = ''
      if (b.pc.connectionState === 'failed' || now - (b.pulse.at || b.started) > 12000) this.drop()
      return
    }
    // 运动帧只发一份；切路后继续使用同一 epoch 和递增序号。
    if (age > 330 || (this.main.rtt > 170 && b.pulse.rtt + 50 < this.main.rtt)) this.controlBackup = true
    else if (!hot || (age < 200 && this.main.rtt + 50 < b.pulse.rtt)) this.controlBackup = false
    if (hot && (videoStall || this.controlBackup) && now - this.lastBackupFrame < 320 && this.lastBackupFrame)
      this.switchVideo(true)
    if (!hot || (this.videoBackup && now - this.lastMainFrame < 250 &&
        (now - this.lastBackupFrame > 420 || !this.controlBackup)))
      this.switchVideo(false)
    dualStatus.value = b.device + (this.videoBackup && this.controlBackup ? '接管图控'
      : this.videoBackup ? '接管图传' : this.controlBackup ? '接管控制' : hot ? '双发' : '待命')
  }

  private drop() {
    this.switchVideo(false)
    this.controlBackup = false
    this.monitor.srcObject = null
    this.backup?.pc.close()
    this.backup = undefined
    this.lastBackupFrame = 0
    dualStatus.value = ''
    this.retryAt = performance.now() + 15000
    if (!this.closed && ['failed','closed'].includes(this.primary.connectionState)) this.hooks.lost()
  }
  close() {
    this.closed = true
    clearInterval(this.timer)
    this.drop()
  }
}
