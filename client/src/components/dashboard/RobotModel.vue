<script setup lang="ts">
import { computed } from 'vue'
import PoseView from '@/components/PoseView.vue'
import { usePoseFeedback } from '@/lib/pose'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const { pose, devices } = usePoseFeedback()
const status = computed(() => {
  if (!wan.online.value) return '离线 · 装配姿态'
  const count = Object.keys(pose.value).length
  if (!count) return '无反馈 · 装配姿态'
  const total = wan.config.value?.waist ? 15 : 14
  return count === total ? '实时反馈' : `部分反馈 ${count}/${total}`
})
</script>

<template>
  <div class="model-box">
    <div class="dv-section-title">
      <span>整机姿态</span>
      <span class="status" title="无反馈的关节显示装配零位">{{ status }}</span>
    </div>
    <PoseView :pose="pose" :eyes="devices?.eyes" />
  </div>
</template>

<style scoped>
.model-box { display: flex; flex-direction: column; min-height: 0; }
.status { color: var(--text-dim); font-size: 12px; font-weight: normal; }
</style>
