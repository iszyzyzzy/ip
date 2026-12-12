<script setup lang="ts">
import { computed, reactive } from 'vue'
import { useWanClient } from '@/lib/wan-client'
import { useInputController } from '@/lib/input-controller'
import type { EyeState } from '@/lib/eye-screen'
import { usePoseFeedback } from '@/lib/pose'
import JoystickPad from '@/components/dashboard/sub/JoystickPad.vue'
import PoseView from '@/components/PoseView.vue'

const props = defineProps<{ eyesFollow?: boolean, eyeSettings?: Record<string, any> | null }>()
const wan = useWanClient()
const input = useInputController()
const { pose, devices } = usePoseFeedback()
const preview = reactive({ yaw: 0, pitch: 0 })
const target = computed(() => wan.online.value ? input.neckPose : preview)
const disabled = computed(() => wan.online.value && input.headDisabled.value)
const axes = [
  { key: 'yaw', label: '偏航', degrees: 80 },
  { key: 'pitch', label: '俯仰', degrees: 20 },
] as const
const limits = computed(() => axes.map(axis => {
  const cfg = wan.online.value && wan.config.value?.neck?.[axis.key]
  const max = axis.degrees * Math.PI / 180
  return { ...axis, low: cfg ? cfg.min_rad : -max, high: cfg ? cfg.max_rad : max }
}))

function stickValue(angle: number, index: number) {
  const { low, high } = limits.value[index]
  const span = angle < 0 ? -low : high
  return span > 0 ? Math.max(-1, Math.min(1, -angle / span)) : 0
}

const eyes = computed<EyeState>(() => {
  const current = devices.value?.eyes
  const draft = wan.online.value ? props.eyeSettings : null
  const config = draft ? { ...draft, simulator: { ...draft.simulator } } : current?.config
  let renderedPose = current?.renderedPose
  if (props.eyesFollow && !wan.online.value) {
    const eye = {
      gazeX: stickValue(target.value.yaw, 0) * 0.6,
      gazeY: stickValue(target.value.pitch, 1) * -0.6,
      openness: 1,
    }
    renderedPose = { left: eye, right: eye }
  }
  return { config, renderedPose, expression: current?.expression }
})

function stick(x: number, y: number) {
  if (wan.online.value) input.setNeckStick(x, y, props.eyesFollow)
  else {
    preview.yaw = -x * limits.value[0].high
    preview.pitch = -y * limits.value[1].high
  }
}

function look(yaw: number, pitch: number) {
  stick(stickValue(yaw, 0), stickValue(pitch, 1))
}

function slide(key: 'yaw' | 'pitch', e: Event) {
  const { yaw, pitch } = target.value
  const value = (e.target as HTMLInputElement).valueAsNumber
  look(key === 'yaw' ? value : yaw, key === 'pitch' ? value : pitch)
}

function degrees(rad: number) {
  return Number.isFinite(rad) ? (rad * 180 / Math.PI).toFixed(1) + '°' : '—'
}
</script>

<template>
  <div class="head-editor">
    <div class="head-stage">
      <PoseView focus="head" :eyes="eyes" :pose="{ ...pose, ...target }" :disabled="disabled" @look="look" />
      <JoystickPad :size="144" :spring="false" :disabled="disabled" :disabled-label="input.headStatus.value"
        :model-x="stickValue(target.yaw, 0)" :model-y="stickValue(target.pitch, 1)"
        top-label="抬头" @change="stick" />
    </div>
    <div v-for="axis in limits" :key="axis.key" class="axis">
      <span>{{ axis.label }}</span>
      <input type="range" :aria-label="axis.label" :disabled="disabled"
        :min="axis.low" :max="axis.high" step="any" :value="target[axis.key]"
        @input="slide(axis.key, $event)" />
      <strong class="mono">{{ degrees(target[axis.key]) }}</strong>
      <span class="mono">{{ degrees(pose[axis.key]) }}</span>
    </div>
    <div class="actions">
      <button class="dv-btn dv-btn-sm" :disabled="wan.online.value && !input.canCenterHead.value"
        @click="wan.online.value ? input.centerHead(eyesFollow) : look(0, 0)">头部回中</button>
      <span>{{ wan.online.value ? '目标 / 实测' : '离线试摆' }}</span>
    </div>
  </div>
</template>

<style scoped>
.head-editor { display: grid; gap: 8px; width: 100%; }
.head-stage { display: flex; align-items: center; gap: 12px; height: var(--head-height, 228px); }
.head-stage > :first-child { height: 100%; }
.axis { display: flex; align-items: center; gap: 6px; font-size: 13px; }
.axis input { min-width: 0; flex: 1; accent-color: var(--cyan); }
.mono { width: 7ch; text-align: right; }
strong { color: var(--cyan-bright); }
.actions { display: flex; justify-content: space-between; align-items: center; color: var(--text-dim); font-size: 12px; }
</style>
