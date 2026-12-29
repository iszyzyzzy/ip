<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { FileAudio, Upload } from 'lucide-vue-next'
import { useWanClient } from '@/lib/wan-client'
import SpeakerPanel from '../dashboard/SpeakerPanel.vue'
import MicMeter from './MicMeter.vue'
import { prepareAudio } from '@/lib/audio-convert'

const wan = useWanClient()
const picker = ref<HTMLInputElement>()
const busy = ref(false)
const status = ref('')
const editing = ref('')
const draft = ref('')
const deleting = ref('')
const locked = computed(() => busy.value || !wan.online.value || wan.stateExpired.value)
const chunk = 32768

function reset() {
  editing.value = deleting.value = ''
}
watch(wan.online, online => {
  reset()
  if (online) void wan.loadSounds()
}, { immediate: true })

async function run(task: () => Promise<void>) {
  if (locked.value) return
  busy.value = true
  status.value = ''
  try {
    await task()
    reset()
  } catch (e) { status.value = (e as Error).message }
  finally { busy.value = false }
}

async function change(op: 'rename' | 'delete', name: string) {
  await wan.rpc('sound_file', { op, name, new_name: op === 'rename' ? draft.value.trim() : '' })
  await wan.loadSounds()
}

function upload() {
  const input = picker.value!
  const source = input.files?.[0]
  input.value = ''
  if (!source) return
  void run(async () => {
    const name = source.name.replace(/\.[^.]+$/, '').trim()
    if (wan.sounds.value.includes(name)) throw new Error('音库已有同名文件，请先重命名')
    status.value = '正在本地转换 · ' + source.name
    const file = await prepareAudio(source)
    const upload_id = crypto.randomUUID()
    for (let offset = 0; offset < file.size; offset += chunk) {
      const part = new Uint8Array(await file.slice(offset,offset + chunk).arrayBuffer())
      status.value = '上传中 · ' + Math.floor(offset / file.size * 100) + '%'
      await wan.rpc('sound_file', { op:'upload', name, upload_id, offset,
        data:btoa(String.fromCharCode(...part)), last:offset + part.length === file.size })
    }
    status.value = '已上传 ' + name
    await wan.loadSounds()
  })
}

async function download(name: string) {
  const parts: ArrayBuffer[] = []
  let offset = 0
  while (true) {
    const res = await wan.rpc('sound_file', { op:'read', name, offset })
    const part = Uint8Array.from(atob(res.data), c => c.charCodeAt(0))
    if (!part.length || offset + part.length > Number(res.size)) throw new Error('文件大小异常，请重新下载')
    parts.push(part.buffer)
    offset += part.length
    status.value = '下载中 · ' + Math.floor(offset / res.size * 100) + '%'
    if (offset === Number(res.size)) break
  }
  const link = document.createElement('a')
  link.href = URL.createObjectURL(new Blob(parts,{ type:'audio/wav' }))
  link.download = name + '.wav'
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 30000)
  status.value = ''
}
</script>

<template>
  <div class="audio">
    <div class="meters"><MicMeter local /><MicMeter /></div>
    <section class="dv-card library">
      <div class="row">
        <strong>机载音库 · {{ wan.online.value ? wan.sounds.value.length : '—' }}</strong>
        <span class="grow" />
        <button class="dv-btn" :disabled="locked" @click="wan.loadSounds()">刷新</button>
        <input ref="picker" hidden type="file" accept="audio/*,.mp3,.flac,.wav,.ogg,.m4a,.aac,.opus" @change="upload" />
        <button class="dv-btn dv-btn-primary" :disabled="locked" @click="picker?.click()"><Upload :size="14"/> 上传音频</button>
      </div>
      <div class="meta" role="status">{{ status || 'MP3、FLAC、WAV 等自动转为 PCM16 WAV · 单声道或双声道 · 转换前后均限 32 MiB' }}</div>
      <div class="player"><SpeakerPanel /></div>
      <p v-if="!wan.online.value">连接车辆后可管理机载音频。</p>
      <p v-else-if="!wan.sounds.value.length">音库为空，上传音频后即可播放。</p>
      <div v-for="name in wan.online.value ? wan.sounds.value : []" :key="name" class="row item">
        <FileAudio :size="16"/>
        <template v-if="editing === name">
          <input v-model="draft" class="dv-input grow" aria-label="新文件名" @keydown.esc="reset" @keydown.enter="run(() => change('rename', name))" />
          <button class="dv-btn" :disabled="locked || !draft.trim()" @click="run(() => change('rename',name))">保存</button>
          <button class="dv-btn" @click="reset">取消</button>
        </template>
        <template v-else>
          <span class="grow">{{ name }}</span>
          <template v-if="deleting === name">
            <button class="dv-btn danger" :disabled="locked" @click="run(() => change('delete',name))">确认删除</button>
            <button class="dv-btn" @click="reset">取消</button>
          </template>
          <template v-else>
            <button class="dv-btn" :disabled="locked" @click="run(() => download(name))">下载</button>
            <button class="dv-btn" :disabled="locked" @click="reset(); editing = draft = name">重命名</button>
            <button class="dv-btn danger" :disabled="locked" @click="reset(); deleting = name">删除</button>
          </template>
        </template>
      </div>
    </section>
  </div>
</template>

<style scoped>
.audio,.meters { display:grid;gap:14px;min-width:0 }
.meters { grid-template-columns:repeat(auto-fit,minmax(min(295px,100%),1fr)) }
.library { padding:18px;font-size:14px }
.row { display:flex;align-items:center;gap:9px;flex-wrap:wrap }
.item { padding:10px 0;border-top:1px solid #8099aa33 }
.grow { flex:1;min-width:80px;overflow-wrap:anywhere }
.meta,p { font-size:13px;color:#94a9bd;margin:9px 0 }
.player { max-width:440px;margin:18px 0 }
.danger { color:#ff938f }
</style>
