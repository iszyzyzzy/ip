<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { Mic, Radio } from 'lucide-vue-next'
import { clientConfig } from '@/lib/settings'
import { useWanClient } from '@/lib/wan-client'

const props = defineProps<{ local?: boolean }>()
const wan = useWanClient()
const active = ref(false)
const db = ref(-60)
const peak = ref(-60)
const message = ref('')
let ctx: AudioContext | undefined
let own: MediaStream | undefined
let id = 0
let generation = 0

function stop() {
  generation++
  cancelAnimationFrame(id)
  own?.getTracks().forEach(t => t.stop())
  own = undefined
  void ctx?.close()
  ctx = undefined
  active.value = false
  peak.value = db.value = -60
}

async function start() {
  const session = ++generation
  message.value = ''
  active.value = true
  try {
    const context = new AudioContext()
    ctx = context
    await context.resume()
    if (generation !== session) return
    let stream = wan.remoteAudioStream.value
    if (props.local) {
      // 本机测试独立采集，不启用喊话轨道，也不回放给扬声器。
      const deviceId = clientConfig.microphone_device_id
      const input = await navigator.mediaDevices.getUserMedia({ audio: {
        deviceId: deviceId ? { exact: deviceId } : undefined,
        echoCancellation: true, noiseSuppression: true, autoGainControl: true,
      } })
      if (generation !== session) { input.getTracks().forEach(t => t.stop()); return }
      own = stream = input
    }
    const track = stream?.getAudioTracks()[0]
    if (!track) throw new Error('等待机载拾音通道')
    const src = context.createMediaStreamSource(new MediaStream([track]))
    const analyser = context.createAnalyser()
    analyser.fftSize = 2048
    src.connect(analyser)
    const data = new Float32Array(analyser.fftSize)
    let last = 0
    const measure = (now: number) => {
      if (track.readyState !== 'live') { stop(); message.value = '音轨已结束'; return }
      if (now - last >= 45) {
        analyser.getFloatTimeDomainData(data)
        let energy = 0, top = 0
        for (const v of data) { energy += v*v; top = Math.max(top,Math.abs(v)) }
        db.value = Math.max(-60,10*Math.log10(energy/data.length))
        peak.value = Math.max(db.value,20*Math.log10(top),peak.value - 0.8)
        message.value = track.muted ? '等待音频数据' : ''
        last = now
      }
      id = requestAnimationFrame(measure)
    }
    id = requestAnimationFrame(measure)
  } catch (e) {
    if (generation === session) { stop(); message.value = (e as Error).message }
  }
}
watch(() => props.local ? clientConfig.microphone_device_id : wan.remoteAudioStream.value, stop)
onBeforeUnmount(stop)
</script>

<template>
  <section class="dv-card meter">
    <div class="head">
      <component :is="local ? Mic : Radio" :size="16" />
      <strong>{{ local ? '客户端麦克风' : '机载麦克风' }}</strong>
      <button class="dv-btn dv-btn-sm" :disabled="!local && !wan.remoteAudioStream.value" @click="active ? stop() : start()">{{ active ? '结束测试' : '开始测试' }}</button>
    </div>
    <div class="readout">
      <span>{{ message || (!local && !wan.remoteAudioStream.value ? '等待机载拾音' : active ? '实时电平 · RMS' : local ? '仅在本机测试，不传至车辆' : '车端回传') }}</span>
      <b class="mono">{{ active && db > -60 ? db.toFixed(1) : '—' }} dBFS</b>
    </div>
    <div role="meter" aria-label="输入电平" aria-valuemin="-60" aria-valuemax="0" :aria-valuenow="db" class="bar">
      <div :style="{width: Math.min(100,-db/0.6)+'%'}"/>
      <i v-if="active" :style="{left: Math.min(99.5,100+peak/0.6)+'%'}"/>
    </div>
    <div class="scale mono"><span v-for="v in [-60,-48,-36,-24,-12,0]" :key="v">{{ v }}</span></div>
  </section>
</template>

<style scoped>
.meter { padding:14px 16px; min-width:0; }
.head,.readout,.scale { display:flex; align-items:center; justify-content:space-between; gap:8px; }
.head { color:#8eeaff; font-size:14px; }
.head button { margin-left:auto; }
.readout { font-size:12px; margin:14px 0 8px; color:#9cbbce; }
.readout b { color:#d7f6ff; white-space:nowrap; }
.bar { position:relative; height:14px; border-radius:2px; background:linear-gradient(90deg,#1bd3a0 0%,#58f3c1 67%,#ffc051 82%,#ff5568 99%); overflow:hidden; }
.bar div { position:absolute; right:0; inset-block:0; background:#16354e; }
.bar::after { content:''; position:absolute; inset:0; background:repeating-linear-gradient(90deg,transparent 0 calc(2% - 2px),#031528 calc(2% - 2px) 2%); }
.bar i { position:absolute; height:100%; width:2px; background:white; z-index:1; }
.scale { font-size:12px; color:#98b9cc; margin-top:6px; }
</style>
