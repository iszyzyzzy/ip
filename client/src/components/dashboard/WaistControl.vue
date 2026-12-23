<script setup lang="ts">
import { computed, ref } from 'vue'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const waist = computed(() => wan.stateExpired.value ? undefined : wan.state.value?.devices?.waist)
const actual = computed(() => waist.value?.online ? Math.round(waist.value.joint_position_rad * 180 / Math.PI) : null)
const draft = ref<number | null>(null)
const error = ref('')
const disabled = computed(() => !wan.controlling.value || actual.value === null || !!wan.state.value?.action || !!wan.snapshot.value?.nav?.active)

async function send(degrees: number) {
  draft.value = null
  if (disabled.value) return
  error.value = ''
  try {
    await wan.setTargets({ waist: { yaw_rad: degrees * Math.PI / 180 } })
  } catch (e) {
    error.value = (e as Error).message
  }
}
</script>

<template>
  <div class="waist">
    <output class="mono">{{ actual === null ? '无反馈' : actual + '°' }}<span v-if="draft !== null"> → {{ draft }}°</span></output>
    <input type="range" aria-label="腰部目标角度" min="-90" max="90" :disabled="disabled"
      :value="draft ?? actual ?? 0" @input="draft = ($event.target as HTMLInputElement).valueAsNumber"
      @change="send(($event.target as HTMLInputElement).valueAsNumber)" @pointercancel="draft = null" />
    <div class="scale"><span>−90°</span><span>0°</span><span>90°</span></div>
    <button class="dv-btn dv-btn-sm" :disabled="disabled" @click="send(0)">腰部回中</button>
    <small v-if="error || waist?.error" :title="error || waist?.error">{{ error || waist?.error }}</small>
  </div>
</template>

<style scoped>
.waist { display: grid; align-content: center; gap: 4px; flex: 1; min-width: 108px; }
output { text-align: center; color: #64eaff; font-size: 15px; }
input { width: 100%; min-width: 0; margin: 0; accent-color: #00d8ff; }
.scale { display: flex; justify-content: space-between; font-size: 11px; color: #a2c6df; }
small { color: #ffab79; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
</style>
