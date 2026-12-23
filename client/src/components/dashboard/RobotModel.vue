<script setup lang="ts">
import { computed, defineAsyncComponent } from 'vue'
import { usePoseFeedback } from '@/lib/pose'
import { commandPose } from '@/lib/command-pose'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const PoseView = defineAsyncComponent(() => import('@/components/PoseView.vue'))
const { pose: simulated, devices, pending } = usePoseFeedback()
const pose = computed(() => wan.demo.value ? simulated.value : commandPose.value)
const status = computed(() => {
  if (pending.value) return pending.value
  if (wan.demo.value) return wan.state.value?.action || '本地模拟'
  return wan.state.value?.action ? '推算 · ' + wan.state.value.action : '指令推算'
})
</script>

<template>
  <div class="model-box">
    <div class="dv-section-title">
      <span>整机姿态</span>
      <span class="status" title="按指令和动作曲线预览，未下发的关节显示装配零位。实测角度见标定页。">{{ status }}</span>
    </div>
    <dv-loading v-if="pending" class="loading">加载中…</dv-loading>
    <PoseView v-else show-frame-switch direct :pose="pose" :eyes="devices?.eyes" />
  </div>
</template>

<style scoped>
.model-box { display: flex; flex-direction: column; min-height: 0; }
.loading { flex: 1; min-height: 0; color: var(--text-dim); }
.status { color: var(--text-dim); font-size: 12px; font-weight: normal; }
</style>
