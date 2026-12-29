<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { MapPlus } from 'lucide-vue-next'
import Floor from '@/components/DemoFloor.vue'
import JoystickPad from '@/components/dashboard/sub/JoystickPad.vue'
import { demoEnabled, useWanClient } from '@/lib/wan-client'
import { useInputController } from '@/lib/input-controller'
import { errorText } from '@/lib/display'

const DemoFloor = demoEnabled ? Floor : undefined
const props = defineProps<{ names: string[], locked: boolean }>()
const input = useInputController()
const wan = useWanClient()
const nav = computed(() => wan.snapshot.value?.nav)
const work = computed(() => nav.value?.work)
const pending = computed(() => nav.value?.mapping?.pending)
const scanning = computed(() => work.value?.robotStatus === 2 || work.value?.robotMapStatus === 2)
const name = ref('')
const remark = ref('')
const bag = ref(false)
const discard = ref(false)
const sending = ref(false)
const notice = ref('')
const preview = ref<HTMLElement>()
const png = ref('')
const trace = ref('')
const imageError = ref('')
const duplicate = computed(() => props.names.includes(name.value.trim()))
const locked = computed(() => props.locked || !nav.value?.mapping || !work.value || !!nav.value?.active || sending.value || !!pending.value || !!wan.state.value?.action)
function releaseStick() {
  input.setButtonDrive(0, 0)
}
onBeforeUnmount(releaseStick)
watch(locked, value => { if (value) releaseStick() })

const status = computed(() => {
  if (!nav.value?.connected) return '请先登录底盘'
  if (!nav.value.mapping) return '更新车端软件后可使用建图功能'
  if (pending.value === 'map_start') return '正在启动建图，可能需要两分钟以上…'
  if (pending.value === 'map_save') return '正在保存地图…'
  if (pending.value === 'map_discard') return '正在停止建图…'
  if (!work.value) return '等待底盘工作状态…'
  if (nav.value.active) return '请先停止导航'
  if (scanning.value) return '建图中'
  return '准备建图'
})

// 大图按需读取，不放进 10 Hz 的整机状态，也不在弱网下堆积请求。
watch(scanning, (active, _, cleanup) => {
  let cancelled = false
  let timer = 0
  cleanup(() => { cancelled = true; clearTimeout(timer) })
  png.value = trace.value = imageError.value = ''
  discard.value = false
  if (!active) return
  async function poll() {
    if (preview.value?.getClientRects().length && !document.hidden && !wan.stateExpired.value) {
      try {
        const data = await wan.rpc('nav_query', { op: 'live_image' })
        if (cancelled) return
        if (wan.demo.value) trace.value = data.map((p: {x:number, y:number}) => p.x + ',' + p.y).join(' ')
        else png.value = data ? 'data:image/png;base64,' + data : ''
        imageError.value = ''
      } catch (err) {
        if (cancelled) return
        png.value = ''
        imageError.value = errorText(err)
      }
    }
    timer = window.setTimeout(poll, wan.demo.value ? 250 : 1000)
  }
  void poll()
}, { immediate: true, flush: 'post' })

async function command(op: 'map_start' | 'map_save' | 'map_discard') {
  if (locked.value) return
  sending.value = true
  notice.value = ''
  try {
    await wan.rpc('nav_task', { op, map: name.value.trim(), bag: bag.value, remark: remark.value.trim() })
    if (wan.demo.value) {
      notice.value = op === 'map_save' ? '地图已保存到本次演示' : op === 'map_discard' ? '已放弃本次建图' : ''
    }
    if (op !== 'map_start') name.value = remark.value = ''
  } catch (err) {
    notice.value = errorText(err)
  } finally {
    sending.value = false
  }
}
</script>

<template>
  <div class="mapping">
    <div ref="preview" class="preview dv-card">
      <svg v-if="wan.demo.value && scanning" viewBox="0 0 680 440">
        <DemoFloor />
        <polyline :points="trace" stroke="#ffc369" stroke-width="5" fill="none" />
        <path v-if="nav?.pose" :transform="`translate(${nav.pose.position.x} ${nav.pose.position.y}) rotate(${nav.pose.angle})`"
          d="M18 0 L-13 -12 L-6 0 L-13 12Z" fill="#24d9ff" stroke="white" stroke-width="2" />
      </svg>
      <img v-else-if="png" :src="png" alt="底盘实时建图" />
      <div v-else class="empty">
        <MapPlus :size="42" />
        <strong>{{ scanning ? '等待实时地图…' : status }}</strong>
        <span>{{ imageError || (wan.demo.value ? '驾驶模拟底盘，记录在展厅中的路线。' : '开始后，底盘将在这里回传实时地图。') }}</span>
      </div>
    </div>
    <aside class="dv-card dv-scroll">
      <strong>{{ status }}</strong>
      <template v-if="!scanning">
        <label>新地图名称<input v-model="name" class="dv-input" placeholder="例如：一楼展厅" :disabled="!!pending" /></label>
        <span v-if="duplicate" class="warn">已有同名地图，请换一个名称。</span>
        <label v-if="!wan.demo.value"><input v-model="bag" type="checkbox" :disabled="!!pending" /> 同时录制建图数据包</label>
        <button class="dv-btn dv-btn-ok" :disabled="locked || !name.trim() || duplicate" @click="command('map_start')">开始建图</button>
      </template>
      <template v-else>
        <span>{{ wan.demo.value ? '橙线为模拟行驶轨迹' : '确认周边环境后低速行驶' }}</span>
        <div class="modes">
          <button v-for="[mode,label] in [['PARK','驻车'],['ACKERMANN','阿克曼'],['SPIN','自旋']] as const" :key="mode"
            :disabled="locked" class="dv-btn dv-btn-sm" :class="{ active: input.mode.value === mode }"
            @click="input.setChassisMode(mode)">{{ label }}</button>
        </div>
        <JoystickPad class="pad" :size="112" :model-x="input.driveStick.value.x" :model-y="input.driveStick.value.y"
          :disabled="locked || input.mode.value === 'PARK'" :lock-y="input.mode.value === 'SPIN'"
          :disabled-label="input.mode.value === 'PARK' ? '驻车' : ''" @change="input.setButtonDrive" />
        <label v-if="!wan.demo.value">备注<input v-model="remark" class="dv-input" placeholder="可选" /></label>
        <button class="dv-btn dv-btn-ok" :disabled="locked || input.mode.value !== 'PARK'" @click="command('map_save')">保存并结束建图</button>
        <span v-if="input.mode.value !== 'PARK'">请先驻车再结束建图</span>
        <button v-else-if="!discard" class="dv-btn" :disabled="locked" @click="discard = true">放弃建图</button>
        <template v-else>
          <button class="dv-btn dv-btn-danger" :disabled="locked" @click="command('map_discard')">确认丢弃本次地图</button>
          <button class="dv-btn" @click="discard = false">继续建图</button>
        </template>
      </template>
      <span v-if="notice || nav?.mapping?.message" role="status">{{ notice || nav?.mapping?.message }}</span>
    </aside>
  </div>
</template>

<style scoped>
.mapping { flex: 1; display: grid; grid-template-columns: minmax(0,1fr) 258px; gap: 14px; min-height: 440px; }
.preview { position: relative; display: grid; place-items: center; background: #071a3280; }
.preview img, svg { position: absolute; width: 100%; height: 100%; object-fit: contain; }
.empty { display: grid; gap: 12px; justify-items: center; padding: 18px; color: var(--text-dim); }
aside { display: flex; flex-direction: column; gap: 13px; padding: 16px; overflow: auto; }
strong, .empty svg { color: var(--cyan-bright); }
.empty svg { position: static; width: 42px; height: 42px; }
.dv-input { display: block; width: 100%; margin-top: 6px; }
.warn, [role=status] { color: var(--warn); overflow-wrap: anywhere; }
.modes { display: flex; gap: 6px; }
.modes button { flex: 1; }
.pad { align-self: center; flex-shrink: 0; }
</style>
