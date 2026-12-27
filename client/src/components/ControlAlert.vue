<script setup lang="ts">
import { useWanClient } from '@/lib/wan-client'

const { errorMessage } = useWanClient()
</script>

<template>
  <div v-if="errorMessage" class="control-alert" role="alert">
    <span class="dv-scroll">{{ errorMessage }}</span>
    <button type="button" aria-label="关闭提示" @click="errorMessage = ''">×</button>
  </div>
</template>

<style scoped>
.control-alert {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 2px 10px;
  border: 1px solid rgba(255, 59, 83, 0.7);
  background: rgba(104, 12, 30, 0.96);
  color: #fff0f1;
  font-size: 14px;
  border-radius: 3px;
}
span { max-height: 36px; line-height: 18px; overflow-wrap: anywhere; }
button { background: none; border: none; color: inherit; font-size: 20px; cursor: pointer; }
</style>
