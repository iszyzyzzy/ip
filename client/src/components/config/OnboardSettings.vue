<script setup lang="ts">
import { ref, watch } from 'vue'
import { useWanClient } from '@/lib/wan-client'
const wan = useWanClient()
const size = ref('640x480'), fps = ref(15), mic = ref('configured')
const ssid = ref(''), password = ref(''), prefer = ref('wifi'), saved = ref<string[]>([])
const netMsg = ref(''), mediaMsg = ref(''), saving = ref(false)
watch(wan.online, async online => {
  password.value = ''
  if (!online) return
  try {
    const c = await wan.rpc('get_capture')
    size.value = c.size; fps.value = c.fps; mic.value = c.mic
  } catch (e) { mediaMsg.value = String(e) }
  try {
    const n = await wan.rpc('get_uplink')
    ssid.value = n.ssid; prefer.value = n.prefer; saved.value = n.saved
  } catch (e) { netMsg.value = String(e) }
}, { immediate: true })
async function saveMedia() {
  saving.value = true
  try {
    await wan.rpc('set_capture', {size: size.value, fps: fps.value, mic: mic.value})
    mediaMsg.value = '已保存，断开并重新连接后生效。'
  } catch (e) { mediaMsg.value = String(e) } finally { saving.value = false }
}
async function saveNet() {
  saving.value = true
  try {
    await wan.rpc('set_uplink', {ssid: ssid.value, password: password.value, prefer: prefer.value})
    password.value = ''; netMsg.value = '车端已接受配置。若会话中断，请重新连接。'
  } catch (e) { netMsg.value = String(e) } finally { saving.value = false }
}
</script>
<template>
  <div class="onboard-grid">
  <section class="dv-card equipment">
    <div class="dv-section-title">车载图传与拾音</div>
    <label>图传分辨率<select v-model="size" class="dv-input"><option v-for="s in ['640x480','800x600','1280x720','1920x1080']" :key="s" :value="s">{{ s.replace('x',' × ') }}</option></select></label>
    <label>输出帧率<select v-model.number="fps" class="dv-input"><option v-for="n in [10,15,20,30]" :key="n" :value="n">{{n}} FPS</option></select></label>
    <label>回传拾音<select v-model="mic" class="dv-input"><option value="configured">车端默认</option><option value="external">独立麦克风</option><option value="camera">摄像头麦克风</option><option value="mix">两支麦克风混音</option></select></label>
    <button class="dv-btn" :disabled="!wan.controlling.value || saving" @click="saveMedia">保存采集设置</button>
    <p v-if="mediaMsg">{{mediaMsg}}</p>
  </section>
  <section class="dv-card equipment">
    <div class="dv-section-title">车端联网</div>
    <label>Wi-Fi 名称<input v-model="ssid" class="dv-input" list="known-wifi" autocomplete="off"><datalist id="known-wifi"><option v-for="s in saved" :key="s">{{s}}</option></datalist></label>
    <label>Wi-Fi 密码<input v-model="password" class="dv-input" type="password" placeholder="已有网络留空不修改" autocomplete="new-password"></label>
    <label>两路都通时优先<select v-model="prefer" class="dv-input"><option value="wifi">Wi-Fi</option><option value="cellular">4G</option></select></label>
    <button class="dv-btn" :disabled="!wan.controlling.value || !ssid || saving" @click="saveNet">应用网络设置</button>
    <p>{{netMsg || '切换网络可能短暂断开遥控。'}}</p>
  </section>
</div>
</template>
<style scoped>
.onboard-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:12px}
.equipment{display:grid;align-content:start;gap:12px;padding:16px}.equipment label{display:grid;gap:5px}.equipment button{justify-self:start}.equipment p{margin:0;color:var(--text-dim)}
</style>
