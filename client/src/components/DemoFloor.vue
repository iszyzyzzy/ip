<script setup lang="ts">
defineProps<{ hideLabels?: boolean }>()
</script>

<template>
  <g pointer-events="none">
    <rect width="680" height="440" rx="16" fill="#071935"/>
    <g stroke="#1e3856" stroke-width="1">
      <path v-for="x in 16" :key="'x'+x" :d="`M${40*x} 0v440`" />
      <path v-for="y in 10" :key="'y'+y" :d="`M0 ${40*y}h680`" />
    </g>
    <g fill="#0b3050" stroke="#287098" stroke-width="3">
      <rect x="21" y="24" rx="18" width="182" height="118"/>
      <rect x="470" y="24" rx="18" width="186" height="118"/>
      <rect x="21" y="266" rx="18" width="182" height="144"/>
      <rect x="470" y="266" rx="18" width="186" height="144"/>
    </g>
    <path d="M289 425H18V18h644v407H391" fill="none" stroke="#42afdb" stroke-width="6" />
    <g v-if="!hideLabels" fill="#94dff9" font-size="26" text-anchor="middle">
      <text x="112" y="92">休息区</text><text x="563" y="79">展示区</text>
      <text x="112" y="304">接待处</text><text x="563" y="346">互动区</text>
      <text x="340" y="362">入口</text>
    </g>
  </g>
</template>
