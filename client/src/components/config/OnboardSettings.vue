<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useWanClient } from '@/lib/wan-client'
import { errorText } from '@/lib/display'
const wan = useWanClient()
const size = ref('640x480'), fps = ref(15), mic = ref('configured')
const codecs = [
  { id: 'vp8', label: 'VP8', hint: '网络较弱时，建议使用自动码率。' },
  { id: 'h264', label: 'H.264', hint: '低延迟，最高支持 720p。网络较弱时建议选择 15 FPS。' },
  { id: 'vp9', label: 'VP9', hint: '压缩效率较高，车端负荷也较高。建议从 15 FPS 开始。' },
] as const
type Codec = typeof codecs[number]['id']
const codec = ref<Codec>('vp8'), bitrate = ref(0)
const ready = ref(false), canEncode = ref(false)
const decoders = globalThis.RTCRtpReceiver?.getCapabilities?.('video')?.codecs ?? []
function supported(id: Codec) {
  if (id === 'vp8') return true
  return decoders.some(c => c.mimeType.toLowerCase() === 'video/' + id &&
    (id !== 'h264' || (/packetization-mode=1/.test(c.sdpFmtpLine ?? '') && /profile-level-id=42/i.test(c.sdpFmtpLine ?? ''))))
}
const rate = computed(() => bitrate.value || (codec.value === 'h264' && size.value === '1280x720'
  ? 120 * Math.max(fps.value, 15) : ({
  '640x480': 480, '800x600': 720, '1280x720': 1200, '1920x1080': 2400,
}[size.value] ?? 480)))
const boost = computed(() => size.value === '1280x720' && fps.value === 15)
const invalid = computed(() => codec.value === 'h264' && size.value === '1920x1080')
function mbps(kbps: number) { return (kbps / 1000) + ' Mbps' }
const ssid = ref(''), password = ref(''), prefer = ref('wifi'), saved = ref<string[]>([])
const netMsg = ref(''), mediaMsg = ref(''), saving = ref(false)
const loading = ref(false)
const blocked = computed(() => {
  if (!wan.online.value) return '连接车辆后可保存采集设置。'
  if (!wan.rpcReady.value) return '等待配置通道就绪…'
  if (loading.value) return '正在读取车端配置…'
  if (!ready.value) return '尚未读到采集设置，请重新读取。'
  if (invalid.value) return 'H.264 需要选择 1280 × 720 或更低的分辨率。'
  if (!supported(codec.value)) return '客户端不支持当前编码，请切换编码。'
  if (!wan.controlling.value) return wan.state.value?.latched
    ? '急停已锁存。确认安全并解锁控制后可保存。'
    : '请先在右上角取得控制，已选参数会保留。'
  return ''
})
async function readMedia() {
  loading.value = true
  mediaMsg.value = ''
  try {
    const c = await wan.rpc('get_capture')
    size.value = c.size; fps.value = c.fps; mic.value = c.mic
    canEncode.value = c.codec != null && c.bitrate_kbps != null
    codec.value = c.codec ?? 'vp8'
    bitrate.value = c.bitrate_kbps ?? 0
    ready.value = true
  } catch (e) { mediaMsg.value = errorText(e) }
  finally { loading.value = false }
}
watch(wan.rpcReady, async online => {
  password.value = ''
  ready.value = canEncode.value = false
  mediaMsg.value = ''
  if (!online) return
  await readMedia()
  try {
    if (wan.demo.value) return
    const n = await wan.rpc('get_uplink')
    ssid.value = n.ssid; prefer.value = n.prefer; saved.value = n.saved
  } catch (e) { netMsg.value = errorText(e) }
}, { immediate: true })
async function saveMedia() {
  saving.value = true
  try {
    const encoding = canEncode.value ? { codec: codec.value, bitrate_kbps: bitrate.value } : {}
    await wan.rpc('set_capture', {size: size.value, fps: fps.value, mic: mic.value, ...encoding})
    mediaMsg.value = wan.demo.value ? '已更新本次演示设置。' : '已保存，驻车后断开并重新连接即可生效。'
  } catch (e) { mediaMsg.value = errorText(e) } finally { saving.value = false }
}
async function saveNet() {
  saving.value = true
  try {
    await wan.rpc('set_uplink', {ssid: ssid.value, password: password.value, prefer: prefer.value})
    password.value = ''; netMsg.value = '车端已接受配置。若会话中断，请重新连接。'
  } catch (e) { netMsg.value = errorText(e) } finally { saving.value = false }
}
</script>
<template>
  <div class="onboard-grid">
  <section class="dv-card equipment">
    <div class="dv-section-title">车载图传与拾音</div>
    <div v-if="!ready || canEncode" class="encoding">
      <div class="choices" role="group" aria-label="视频编码">
        <button v-for="item in codecs" :key="item.id" class="dv-btn" type="button"
          :disabled="!supported(item.id) || saving" :aria-pressed="codec === item.id"
          @click="codec = item.id; mediaMsg = ''">{{ item.label }}{{ supported(item.id) ? '' : '（不支持）' }}</button>
      </div>
      <p>{{ codecs.find(c => c.id === codec)?.hint }}</p>
      <label>目标码率
        <select v-model.number="bitrate" class="dv-input" @change="mediaMsg = ''">
          <option :value="0">自动码率</option>
          <option v-for="n in [480,720,1200,1500,1800,2400,3000,4000,6000]" :key="n" :value="n">{{ mbps(n) }}</option>
        </select>
      </label>
      <p class="rate">{{ boost ? 'Wi-Fi / 4G' : '目标码率' }} {{ mbps(rate) }}<template v-if="boost"> · 有线连接 30 FPS / {{ mbps(rate * 2) }}</template></p>
    </div>
    <p v-else-if="ready">更新车端软件后可调整编码和码率。</p>
    <label>图传分辨率<select v-model="size" class="dv-input"><option v-for="s in ['640x480','800x600','1280x720','1920x1080']" :key="s" :value="s">{{ s.replace('x',' × ') }}</option></select></label>
    <label>输出帧率<select v-model.number="fps" class="dv-input"><option v-for="n in [10,15,20,30]" :key="n" :value="n">{{n}} FPS</option></select></label>
    <label>回传拾音<select v-model="mic" class="dv-input"><option value="configured">车端默认</option><option value="external">独立麦克风</option><option value="camera">摄像头麦克风</option><option value="mix">两支麦克风混音</option></select></label>
    <p v-if="blocked" class="warn">{{ blocked }}</p>
    <button v-if="!ready && wan.rpcReady.value && !loading" class="dv-btn" @click="readMedia">重新读取采集设置</button>
    <button v-else class="dv-btn" :disabled="!!blocked || saving" @click="saveMedia">{{ saving ? '正在验证并保存…' : '保存采集设置' }}</button>
    <p v-if="mediaMsg">{{mediaMsg}}</p>
  </section>
  <section v-if="!wan.demo.value" class="dv-card equipment">
    <div class="dv-section-title">车端联网</div>
    <label>Wi-Fi 名称<input v-model="ssid" class="dv-input" list="known-wifi" autocomplete="off"><datalist id="known-wifi"><option v-for="s in saved" :key="s">{{s}}</option></datalist></label>
    <label>Wi-Fi 密码<input v-model="password" class="dv-input" type="password" placeholder="已有网络留空不修改" autocomplete="new-password"></label>
    <label>优先使用的网络<select v-model="prefer" class="dv-input"><option value="wifi">Wi-Fi</option><option value="cellular">4G</option></select></label>
    <button class="dv-btn" :disabled="!wan.controlling.value || !ssid || saving" @click="saveNet">应用网络设置</button>
    <p>{{netMsg || '切换网络可能短暂断开遥控。'}}</p>
  </section>
</div>
</template>
<style scoped>
.onboard-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:12px;font-size:14px}
.encoding { display: grid; gap: 8px; }
.choices { display: grid; grid-template-columns: repeat(3, 1fr); gap: 6px; }
.choices .dv-btn { width: 100%; justify-content: center; }
.choices [aria-pressed=true] { color: white; border-color: #00d8ff; background: #006aa8; }
.equipment .rate { color: #68e5ff; }
.equipment .warn { color: #ffc45e; }
.equipment{display:grid;align-content:start;gap:12px;padding:16px}.equipment label{display:grid;gap:5px}.equipment button{justify-self:start}.equipment p{margin:0;color:var(--text-dim)}
</style>
