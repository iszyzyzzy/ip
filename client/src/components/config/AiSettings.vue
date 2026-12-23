<script setup lang="ts">
import { ref, watch } from 'vue'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()
const settings = ref({ url: '', model: '', prompt: '', tts: 'xfyun', wake_word: '', has_key: false })
const savedUrl = ref('')
const key = ref('')
const clearKey = ref(false)
const msg = ref('')
const loaded = ref(false)
const busy = ref(false)

async function sync(save = false) {
  busy.value = true
  msg.value = ''
  try {
    const result = await wan.rpc(save ? 'set_ai' : 'get_ai', save ? {
      settings: { ...settings.value, key: key.value, clear_key: clearKey.value },
    } : {})
    settings.value = result
    savedUrl.value = result.url
    loaded.value = true
    clearKey.value = false
    key.value = ''
    if (save) msg.value = wan.demo.value ? '演示设置已更新，不会调用接口' : '已保存，下一轮对话生效'
  } catch (err) { msg.value = String(err) }
  finally { busy.value = false }
}

watch(() => wan.online.value, online => {
  key.value = ''
  loaded.value = false
  if (online) sync()
}, { immediate: true })
</script>

<template>
  <form class="dv-card ai dv-scroll" @submit.prevent="sync(true)">
    <div class="dv-section-title">
      车载语音问答
      <button class="dv-btn dv-btn-sm" type="button" :disabled="busy || !wan.online.value" @click="sync()">重新读取</button>
    </div>
    <p v-if="!wan.online.value">连接车辆后可读取车端设置。</p>
    <fieldset :disabled="busy || !loaded">
      <label class="wide">对话接口 · OpenAI 兼容 SSE
        <input class="dv-input mono" type="url" required v-model.trim="settings.url" placeholder="https://服务地址/v1/chat/completions" />
      </label>
      <label>模型名称<input required class="dv-input" v-model.trim="settings.model" placeholder="模型或知识库应用 ID" /></label>
      <label>现场回答音色来源
        <select class="dv-select" v-model="settings.tts">
          <option value="local">车载本地</option><option value="xfyun">讯飞</option>
          <option value="doubao">豆包 TTS 3.0</option><option value="deepseek">DeepSeek</option>
        </select>
      </label>
      <label v-if="!wan.demo.value">接口密钥<input v-model="key" class="dv-input" type="password" autocomplete="new-password"
        :placeholder="settings.has_key && savedUrl === settings.url ? '留空保留原密钥' : '无鉴权服务可留空'" /></label>
      <label v-if="!wan.demo.value" class="clear"><input type="checkbox" v-model="clearKey" :disabled="!!key || !settings.has_key" />移除保存的密钥</label>
      <label class="wide">系统提示词<textarea class="dv-input" rows="6" maxlength="2000" v-model="settings.prompt"></textarea></label>
    </fieldset>
    <div class="actions">
      <button class="dv-btn dv-btn-ok" :disabled="!loaded || !wan.controlling.value || busy">{{ wan.demo.value ? '保存演示设置' : '保存到车端' }}</button>
      <span v-if="loaded">{{ settings.wake_word ? '唤醒词：' + settings.wake_word : '车端未启用唤醒' }}</span>
      <span role="status">{{ msg }}</span>
    </div>
  </form>
</template>

<style scoped>
.ai { padding: 20px; height: 100%; font-size: 14px; }
fieldset { border: 0; padding: 0; margin: 24px 0; display: grid; gap: 20px; grid-template-columns: 1fr 1fr; }
label { display: grid; gap: 8px; }
.wide { grid-column: 1 / -1; }
.clear, .actions { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
textarea { resize: vertical; height: auto; line-height: 1.65; }
</style>
