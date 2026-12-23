<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Pause, Play, Square, Volume2, VolumeX } from 'lucide-vue-next'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const selected = ref('')
const draft = ref<number>()
const volumeDraft = ref<number>()
const audio = computed(() => wan.state.value?.audio)
const track = computed(() => audio.value?.preset)
const volume = computed(() => volumeDraft.value ?? audio.value?.volume ?? 100)
const active = computed(() => ['playing','buffering','rebuffering','draining','paused'].includes(track.value?.phase))
const paused = computed(() => track.value?.phase === 'paused')
const duration = computed(() => track.value?.duration_ms || 0)
const position = computed(() => draft.value ?? track.value?.position_ms ?? 0)
const disabled = computed(() => !wan.online.value || wan.stateExpired.value)
const time = (ms: number) => Math.floor(ms / 60000) + ':' + String(Math.floor(ms / 1000) % 60).padStart(2, '0')
watch(wan.sounds, names => {
  if (!names.includes(selected.value)) selected.value = names[0] ?? ''
}, { immediate:true })
watch(() => track.value?.stream_id, () => {
  draft.value = undefined
  if (track.value?.name) selected.value = track.value.name
}, { immediate:true })

async function send(params: Record<string,unknown>) {
  try { await wan.rpc('speaker', params) }
  catch (e) { wan.errorMessage.value = (e as Error).message }
}
function control(params: Record<string,unknown>) {
  return send({ expected_stream: track.value.stream_id, ...params })
}
async function seek() {
  if (draft.value == null || !active.value) return
  await control({ seek_ms: Math.min(draft.value, duration.value - 1) })
  draft.value = undefined
}
async function adjust() {
  await send({ volume: volume.value })
  volumeDraft.value = undefined
}
</script>

<template>
  <section class="speaker-panel dv-card">
    <div class="line title"><strong>预制音频</strong><span class="mono">{{ time(position) }} / {{ time(duration) }}</span></div>
    <div class="line">
      <select v-model="selected" class="dv-input" aria-label="预制音频" :disabled="disabled || !wan.sounds.value.length">
        <option v-if="!wan.sounds.value.length" value="">{{ wan.online.value ? '音库为空' : '等待连接' }}</option>
        <option v-for="name in wan.sounds.value" :key="name" :value="name">{{ name }}</option>
      </select>
      <button v-if="active && selected === track?.name" class="dv-btn dv-btn-sm" :disabled="disabled" :title="paused ? '继续' : '暂停'" @click="control({paused:!paused})">
        <component :is="paused ? Play : Pause" :size="14"/>
      </button>
      <button v-else class="dv-btn dv-btn-sm" title="播放" :disabled="disabled || !selected" @click="send({sound:selected})"><Play :size="14"/></button>
      <button class="dv-btn dv-btn-sm" :disabled="disabled || !active" title="停止预制音频" @click="control({stop:true})"><Square :size="13"/></button>
    </div>
    <input class="progress" aria-label="播放进度" type="range" min="0" :max="duration || 1" :value="position" :disabled="disabled || !active"
      :title="track?.name" @input="draft=($event.target as HTMLInputElement).valueAsNumber" @change="seek" @pointercancel="draft=undefined" />
    <label class="line"><component :is="volume ? Volume2 : VolumeX" :size="15"/>
      <input aria-label="音量" type="range" min="0" max="100" :value="volume" :disabled="disabled"
        @input="volumeDraft=($event.target as HTMLInputElement).valueAsNumber" @change="adjust" @pointercancel="volumeDraft=undefined"/>
      <span class="mono">{{ volume }}%</span>
    </label>
  </section>
</template>

<style scoped>
.speaker-panel { display:flex; flex-direction:column; padding:10px; gap:6px; justify-content: space-between; }
.line { display:flex; align-items:center; gap:5px; font-size:12px; white-space:nowrap; }
.title { justify-content:space-between; color:#69ebff; }
strong { font-size:14px; }
.mono { color:#a8d4e9; font-variant-numeric:tabular-nums; }
.line select,.line input { flex:1; min-width:0; width:0; }
select { padding:4px; font-size:12px; }
button { padding:5px; }
input { margin:0; accent-color:#63dff7; min-width:0; cursor:pointer; }
input:disabled { cursor:default; opacity:.45; }
.progress { width:100%; accent-color:#49edc6; }
</style>
