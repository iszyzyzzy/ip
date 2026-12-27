<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { Channel, invoke, isTauri } from '@tauri-apps/api/core'
import { useWanClient } from '@/lib/wan-client'

import { clientConfig } from '@/lib/settings'
const wan = useWanClient()
const robotId = ref('')
const port = ref(0)
const status = ref('')
const active = ref(false)
let channel: RTCDataChannel | undefined

function close(message = '') {
  const current = channel
  if (!current) return
  channel = undefined
  active.value = false
  status.value = message
  port.value = 0
  current.close()
  void invoke('rescue_close')
}

function open() {
  robotId.value = clientConfig.robot_id.replace(/[^a-zA-Z0-9.-]/g, '_')
  const dc = wan.openRescueChannel()
  channel = dc
  active.value = true
  status.value = '正在连接维护通道…'
  dc.binaryType = 'arraybuffer'
  const fail = (err: unknown) => { if (dc === channel) close(String(err)) }
  dc.onclose = () => fail('连接已关闭')
  dc.onerror = () => fail('SSH 通道中断')
  let pending = Promise.resolve()
  dc.onmessage = ({ data }) => {
    if (typeof data === 'string') return fail(data)
    // 按到达顺序写回本机，避免并发 IPC 将 SSH 字节流重排。
    pending = pending.then(async () => {
      if (dc === channel) await invoke('rescue_write', { data: Array.from(new Uint8Array(data)) })
    }).catch(fail)
  }
  dc.onopen = async () => {
    const output = new Channel<number[]>()
    output.onmessage = bytes => {
      if (dc !== channel) return
      if (!bytes.length) return close('本机 SSH 已断开')
      status.value = '已接入本机终端'
      dc.send(new Uint8Array(bytes))
    }
    try {
      const local = await invoke<number>('rescue_open', { output })
      if (dc !== channel) return
      port.value = local
      status.value = '等待本机终端连接'
    } catch (err) { fail(err) }
  }
}

watch(wan.online, online => { if (!online) close('遥控会话已断开') })
onBeforeUnmount(() => close())
</script>

<template>
  <details v-if="isTauri()" class="dv-card rescue">
    <summary>远程维护<span v-if="active" class="dv-pill warn">{{ port ? '维护通道已开启' : '正在连接' }}</span></summary>
    <div class="controls">
      <span>{{ status || 'SSH 仅允许本机连接，离开本页即关闭。' }}</span>
      <button v-if="active" class="dv-btn dv-btn-sm dv-btn-warn" @click="close()">关闭通道</button>
      <button v-else class="dv-btn dv-btn-sm" :disabled="!wan.online.value" @click="open">开启维护通道</button>
    </div>
    <code v-if="port">ssh -o HostKeyAlias=robot-{{ robotId }} -p {{ port }} iprpi@127.0.0.1</code>
  </details>
</template>

<style scoped>
.rescue { padding: 14px; font-size: 14px; }
summary { width: fit-content; cursor: pointer; }
.dv-pill { margin-left: 12px; }
.controls { display: flex; align-items: center; justify-content: space-between; margin-top: 10px; }
code { user-select: all; color: var(--cyan-bright); }
</style>
