<script setup lang="ts">
import { computed, defineAsyncComponent, shallowRef, watch } from 'vue'
import { usePoseFeedback, type Pose } from '@/lib/pose'
import { createPoseCorrection } from '@/lib/pose-correction'
import { commandPose } from '@/lib/command-pose'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const PoseView = defineAsyncComponent(() => import('@/components/PoseView.vue'))
const { feedback, devices, pending } = usePoseFeedback(true)
const correction = createPoseCorrection()
const overrides = shallowRef<Pose>({})
watch([pending, wan.configRevision, wan.demo], () => {
  correction.reset()
  overrides.value = {}
})
watch(feedback, ({ angles, times }) => {
  if (!wan.demo.value && !pending.value)
    overrides.value = correction.update(commandPose.value, angles, times)
}, { immediate: true })
const labels: Record<string, string> = { yaw: '头部偏航', pitch: '头部俯仰', waist: '腰部',
  wheel0: '右前轮', wheel1: '右后轮', wheel2: '左后轮', wheel3: '左前轮' }
const affected = computed(() => Object.keys(overrides.value).map(key =>
  labels[key] ?? (key.startsWith('left_arm') ? '左臂' : '右臂') + (Number(key.slice(-1)) + 1) + '轴'))
const hint = computed(() => affected.value.length
  ? affected.value.join('、') + '：已显示实测角度，请检查是否受阻。连续 3 次偏差不超过 10° 后恢复推算。'
  : '按指令推算。连续 5 次有效反馈偏差超过 20° 时，该轴显示实测角度。')
const pose = computed(() => {
  if (wan.demo.value) return feedback.value.angles
  if (!affected.value.length) return commandPose.value
  return { ...commandPose.value, ...overrides.value }
})
const status = computed(() => {
  if (pending.value) return pending.value
  if (wan.demo.value) return wan.state.value?.action || '本地模拟'
  const action = wan.state.value?.action
  if (affected.value.length) return (affected.value.length === 1 ? affected.value[0] : affected.value.length + ' 轴') + '偏差过大'
  return action ? '推算 · ' + action : '指令推算'
})
</script>

<template>
  <div class="model-box">
    <div class="dv-section-title">
      <span>整机姿态</span>
      <span class="status" :class="{ warning: affected.length }" :title="hint" role="status">{{ status }}</span>
    </div>
    <dv-loading v-if="pending" class="loading">加载中…</dv-loading>
    <PoseView v-else show-frame-switch direct :pose="pose" :eyes="devices?.eyes" />
  </div>
</template>

<style scoped>
.model-box { display: flex; flex-direction: column; min-height: 0; }
.loading { flex: 1; min-height: 0; color: var(--text-dim); }
.status { color: var(--text-dim); font-size: 12px; font-weight: normal; }
.status.warning { color: #ffb347; font-weight: 700; }
</style>
