<script setup lang="ts">
import { ref, watch } from 'vue'
import { useWanClient } from '@/lib/wan-client'
import { errorText } from '@/lib/display'

const wan = useWanClient()
const settings = ref({ url: '', model: '', prompt: '', tts: 'xfyun', wake_word: '', has_key: false,
  voices: {} as Record<string, string>, speakers: 0 })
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
    if (save) msg.value = wan.demo.value ? '已保存，仅本次演示有效' : '已保存，下一轮对话生效'
  } catch (err) { msg.value = errorText(err) }
  finally { busy.value = false }
}

watch(wan.rpcReady, online => {
  key.value = ''
  loaded.value = false
  if (online) sync()
}, { immediate: true })
</script>

<template>
  <form class="dv-card ai dv-scroll" @submit.prevent="sync(true)">
    <div class="dv-section-title">
      车载语音问答
      <button class="dv-btn dv-btn-sm" type="button" :disabled="busy || !wan.rpcReady.value" @click="sync()">重新读取</button>
    </div>
    <p v-if="!loaded && !msg">{{ wan.online.value ? '正在读取语音设置…' : '连接车辆后可设置语音和唤醒词。' }}</p>
    <fieldset v-if="loaded" :disabled="busy">
      <label>语音合成服务
        <select class="dv-select" v-model="settings.tts">
          <option value="local">车载本地</option><option value="xfyun">讯飞</option>
          <option value="doubao">豆包 TTS 3.0</option><option value="deepseek">DeepSeek</option>
        </select>
      </label>
      <template v-if="settings.voices">
        <label v-if="settings.tts === 'local'">本地音色
          <select class="dv-select" v-model="settings.voices.local">
            <option value="">自动选择</option>
            <option v-for="n in settings.speakers" :key="n" :value="String(n - 1)">本地音色 {{ n - 1 }}</option>
          </select>
        </label>
        <label v-else>音色 ID
          <input class="dv-input mono" required maxlength="128" v-model.trim="settings.voices[settings.tts]" />
        </label>
        <label>唤醒词 · 留空关闭车载唤醒
          <input class="dv-input" maxlength="32" v-model.trim="settings.wake_word" placeholder="例如：你好机器人" />
        </label>
      </template>
      <p v-else>更新车端语音服务后可修改音色和唤醒词。</p>
      <details class="wide">
        <summary>对话服务设置</summary>
        <div class="service">
          <label class="wide">服务地址（兼容 OpenAI 流式接口）
            <input class="dv-input mono" type="url" required v-model.trim="settings.url" />
          </label>
          <label>模型名称<input required class="dv-input" v-model.trim="settings.model" placeholder="模型或知识库应用 ID" /></label>
          <label v-if="!wan.demo.value">接口密钥<input v-model="key" class="dv-input" type="password" autocomplete="new-password"
            :placeholder="settings.has_key && savedUrl === settings.url ? '留空保留原密钥' : '无鉴权服务可留空'" /></label>
          <label v-if="!wan.demo.value" class="clear wide"><input type="checkbox" v-model="clearKey" :disabled="!!key || !settings.has_key" />移除保存的密钥</label>
          <label class="wide">系统提示词<textarea class="dv-input" rows="6" maxlength="2000" v-model="settings.prompt"></textarea></label>
        </div>
      </details>
    </fieldset>
    <div class="actions">
      <button v-if="loaded" class="dv-btn dv-btn-ok" :disabled="!wan.controlling.value || busy">{{ wan.demo.value ? '保存演示设置' : '保存到车端' }}</button>
      <span role="status">{{ msg }}</span>
    </div>
  </form>
</template>

<style scoped>
.ai { padding: 20px; height: 100%; font-size: 14px; }
fieldset, .service { border: 0; padding: 0; margin: 20px 0; display: grid; gap: 18px; grid-template-columns: 1fr 1fr; }
.service { margin-bottom: 0; }
summary { width: fit-content; cursor: pointer; color: var(--cyan-bright); }
label { display: grid; gap: 8px; }
.wide { grid-column: 1 / -1; }
.clear, .actions { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
textarea { resize: vertical; height: auto; line-height: 1.65; }
</style>
