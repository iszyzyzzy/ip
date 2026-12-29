<script setup lang="ts">
import { errorText } from '@/lib/display'
import { computed, ref, watch } from 'vue'
import PoseView from '@/components/PoseView.vue'
import { usePoseFeedback } from '@/lib/pose'
import { useWanClient } from '@/lib/wan-client'

const props = defineProps<{ seconds: number }>()
const emit = defineEmits<{ moved: [] }>()
const wan = useWanClient()
const { devices, pose, pending } = usePoseFeedback()
const axis = computed(() => wan.online.value ? wan.config.value?.waist?.axis ??
  (devices.value?.waist?.online ? { min_rad: -Math.PI / 2, max_rad: Math.PI / 2 } : null) : null)
const draft = ref<number>()
const busy = ref(false)
const error = ref('')
const deg = 180 / Math.PI
// 未标定时的范围仅用于看模型，不能作为电机行程。
const low = computed(() => axis.value?.min_rad ?? -Math.PI / 4)
const high = computed(() => axis.value?.max_rad ?? Math.PI / 4)
const angle = computed(() => draft.value ?? pose.value.waist ?? 0)
const target = computed(() => ({ ...pose.value, waist: angle.value }))
const waiting = computed(() => pending.value || (!axis.value ? '腰部未标定' : pose.value.waist == null ? '等待腰部反馈…' : ''))
const status = computed(() => {
  if (waiting.value) return waiting.value
  if (!wan.controlling.value) return '未取得控制'
  if (wan.state.value?.action || wan.snapshot.value?.nav?.active || wan.state.value?.teaching_mask) return '请先结束动作、导航或示教'
  const c = devices.value?.chassis
  if (!wan.state.value?.simulated && wan.config.value?.chassis.enabled &&
      (c?.mode?.mode !== 3 || c.mode.switching || c.motion?.speed_m_s !== 0 || c.motion.yaw_rate_rad_s !== 0)) return '请先驻车'
  if (!(props.seconds >= 0.001 && props.seconds <= 9.999)) return '请检查运动时间'
  return ''
})
watch([waiting, wan.configRevision], () => { draft.value = undefined; error.value = '' })

function adjust(rad: number) {
  draft.value = Math.max(low.value, Math.min(high.value, rad))
}

async function move() {
  if (status.value || busy.value || draft.value == null) return
  busy.value = true
  error.value = ''
  try {
    await wan.setTargets({ waist: { yaw_rad: angle.value, duration_ms: Math.round(props.seconds * 1000) } })
    emit('moved')
  } catch (err) { error.value = errorText(err) }
  finally { busy.value = false }
}
</script>

<template>
  <div class="waist">
    <div class="preview dv-card">
      <PoseView :inactive="!!waiting" :pose="target" :eyes="devices?.eyes" focus="waist" @turn="adjust" />
      <span v-if="!waiting">左右拖动上衣或裙摆试摆，拖空白处旋转视角</span>
    </div>
    <div class="values dv-card">
      <div class="dv-section-title">
        <span>腰部旋转</span>
        <strong v-if="!waiting" class="mono">{{ (angle * deg).toFixed(1) }}°</strong>
      </div>
      <input type="range" :disabled="!!waiting" aria-label="腰部角度" step="0.1" :min="Math.ceil(low * deg * 10) / 10" :max="Math.floor(high * deg * 10) / 10"
        :value="angle * deg" @input="adjust(($event.target as HTMLInputElement).valueAsNumber / deg)" />
      <div v-if="axis" class="limits mono"><span>{{ (low * deg).toFixed(1) }}°</span><span>{{ (high * deg).toFixed(1) }}°</span></div>
      <span v-if="pose.waist != null">{{ wan.demo.value ? '模拟' : '实测' }} {{ (pose.waist * deg).toFixed(1) }}°</span>
      <div class="buttons">
        <button class="dv-btn dv-btn-sm" :disabled="!!waiting" @click="adjust(0)">目标归零</button>
        <button v-if="axis" class="dv-btn dv-btn-sm" :disabled="!!waiting" @click="draft = undefined">跟随反馈</button>
        <button class="dv-btn dv-btn-sm dv-btn-ok" :disabled="!!status || busy || draft == null" @click="move">移动</button>
      </div>
      <span>{{ error || status || '点击移动后，待腰部停稳再采集实测角度' }}</span>
    </div>
  </div>
</template>

<style scoped>
.waist { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; }
.preview, .values { display: flex; flex-direction: column; gap: 12px; padding: 12px; font-size: 12px; color: var(--text-dim); min-width: 0; }
.preview { min-height: 360px; }
.preview > span { text-align: center; }
.values { justify-content: center; }
strong { color: var(--warn); }
input { accent-color: var(--cyan); }
.limits { display: flex; justify-content: space-between; margin-top: -8px; }
.buttons { display: flex; flex-wrap: wrap; gap: 8px; }
@media (max-width: 1140px) { .waist { grid-template-columns: 1fr; } }
</style>
