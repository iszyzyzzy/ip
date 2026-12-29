<script setup lang="ts">
import { computed } from 'vue'
import DemoFloor from '@/components/DemoFloor.vue'
import { useWanClient } from '@/lib/wan-client'
import { usePoseFeedback } from '@/lib/pose'

const wan = useWanClient()
const nav = computed(() => wan.snapshot.value?.nav)
const car = computed(() => nav.value?.pose)
const { pose } = usePoseFeedback()
const angles = computed(() => [
  ['头部偏航', pose.value.yaw], ['头部俯仰', pose.value.pitch], ['腰部', pose.value.waist],
  ['左肩侧抬', pose.value.left_arm0], ['右肩侧抬', pose.value.right_arm0],
] as const)
</script>

<template>
  <div class="demo-info dv-scroll">
    <div class="dv-section-title">{{ nav?.work?.mapName }}<span>{{ nav?.work?.robotNavDetailStatusText }}</span></div>
    <svg v-if="car" viewBox="0 0 680 440" aria-label="模拟底盘位置">
      <DemoFloor />
      <g :transform="`translate(${car.position.x} ${car.position.y}) rotate(${car.angle})`">
        <circle r="40" fill="#12e9f33d" stroke="#3ee8f7" stroke-width="2"/>
        <path d="M29 0 L-19 -17 L-9 0 L-19 17Z" fill="#4cf6ff" stroke="white" stroke-width="3" />
      </g>
    </svg>
    <div v-if="car" class="line mono">
      <span>X {{ car.position.x.toFixed(0) }}　Y {{ car.position.y.toFixed(0) }}</span>
      <span>{{ car.angle.toFixed(1) }}°</span>
    </div>
    <div class="dv-section-title">关节角度</div>
    <div v-for="[name, rad] in angles" :key="name" class="line">
      {{ name }}
      <strong class="mono">{{ ((rad ?? 0) * 180 / Math.PI).toFixed(1) }}°</strong>
    </div>
    <p>退出演示将清空本次动作和设置。</p>
  </div>
</template>

<style scoped>
.demo-info { display: flex; flex-direction: column; gap: 14px; height: 100%; overflow: auto; font-size: 14px; }
svg { width: 100%; flex: none; }
svg :deep(text) { font-size: 36px; }
@media (max-height: 810px) {
  .demo-info { gap: 7px; }
  .dv-section-title { margin-bottom: 0; }
}
.line { display: flex; justify-content: space-between; align-items: center; }
strong { color: var(--cyan-bright); }
p, .dv-section-title span { font-size: 13px; color: var(--text-dim); font-weight: normal; line-height: 1.7; margin: 0; }
</style>
