<script setup lang="ts">
import { computed, defineAsyncComponent } from 'vue'
import { usePoseFeedback } from '@/lib/pose'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const PoseView = defineAsyncComponent(() => import('@/components/PoseView.vue'))
const { pose, devices, pending } = usePoseFeedback()
const status = computed(() => {
  if (pending.value) return pending.value
  if (wan.demo.value) return wan.state.value?.action || '本地模拟'
  const count = Object.keys(pose.value).length
  if (!count) return '等待姿态反馈…'
  const total = devices.value?.waist ? 15 : 14
  return count === total ? '实时反馈' : `部分反馈 ${count}/${total}`
})
</script>

<template>
  <div class="model-box">
    <div class="dv-section-title">
      <span>整机姿态</span>
      <span class="status" title="反馈中断的关节保留最后姿态，首次反馈前显示装配零位">{{ status }}</span>
    </div>
    <dv-loading v-if="pending || !Object.keys(pose).length" class="loading">加载中…</dv-loading>
    <PoseView v-else show-frame-switch :pose="pose" :eyes="devices?.eyes" />
  </div>
</template>

<style scoped>
.model-box { display: flex; flex-direction: column; min-height: 0; }
.loading { flex: 1; min-height: 0; color: var(--text-dim); }
.status { color: var(--text-dim); font-size: 12px; font-weight: normal; }
</style>
