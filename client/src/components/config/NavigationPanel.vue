<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import FloorPlan from '@/components/DemoFloor.vue'
import MappingPanel from './MappingPanel.vue'
import MapStudio from './MapStudio.vue'
import { demoEnabled, useWanClient } from '@/lib/wan-client'
import { downloadMap, uploadMap, readWalls, readRoutes, readRoads, type Editor, type Floor, type Plan } from '@/lib/map-files'

const DemoFloor = demoEnabled ? FloorPlan : undefined
const wan = useWanClient()
const nav = computed(() => wan.snapshot.value?.nav)
const live = computed(() => nav.value?.work)
const groups = {
  work: { navigate: '导航任务', point: '点位', route: '路径', road: '路网' },
  admin: { build: '地图构建', edit: '地图编辑', files: '导入导出' },
}
type Page = Editor | 'navigate' | 'build' | 'files'
const page = ref<Page>('navigate')
const admin = computed(() => page.value in groups.admin)
const user = ref('admin')
const password = ref('')
const relogin = ref(false)
const busy = ref(false)
const planReady = ref(false)
const msg = ref('')
const maps = ref<Floor[]>([])
const selected = ref('')
const floor = computed(() => maps.value.find(m => m.name === selected.value))
const current = computed(() => !!floor.value && live.value?.mapName === selected.value)
const pose = computed(() => current.value ? nav.value?.pose : null)
const blank = (): Plan => ({points: [], walls: [], routes: [], roads: []})
const plan = ref<Plan>(blank())
const points = computed(() => plan.value.points)
const version = ref(0)
const file = ref<File>()
const picker = ref<HTMLInputElement>()
const image = ref('')
const goal = ref<{ id?: number, x: number, y: number, angle: number }>()
const road = ref(false)
const confirmTrail = ref(false)
const routeId = ref<number>()
const route = computed(() => plan.value.routes.find(r => r.id === routeId.value))
const routeLine = computed(() => route.value?.points.map(sn => {
  const p = points.value.find(pt => pt.pointSn === sn)
  return p ? p.x + ',' + p.y : ''
}).join(' '))
const trail = computed(() => floor.value?.trace?.map(p => p.x + ',' + p.y).join(' '))
const importing = computed(() => nav.value?.mapping?.pending === 'import')
const locked = computed(() => !wan.controlling.value || wan.stateExpired.value || busy.value || !!wan.state.value?.teaching_mask || importing.value)
const readOnly = computed(() => locked.value || !!nav.value?.active || !live.value || !!wan.state.value?.action)

async function run(fn: () => Promise<void>) {
  busy.value = true
  msg.value = ''
  try { await fn() } catch (err) { msg.value = String(err) }
  finally { busy.value = false }
}

function query(op: string) {
  return wan.rpc('nav_query', { op, map: selected.value })
}

async function loadMap() {
  confirmTrail.value = false
  image.value = ''
  version.value++
  planReady.value = false
  plan.value = blank()
  goal.value = routeId.value = undefined
  road.value = false
  if (!floor.value) return
  if (!wan.demo.value) image.value = 'data:image/png;base64,' + await query('image')
  plan.value.points = (await query('points')) ?? []
  if (nav.value?.tools) {
    plan.value.walls = readWalls(await query('walls') ?? [])
    plan.value.routes = readRoutes(await query('routes') ?? [])
    plan.value.roads = readRoads(await query('roads') ?? [])
    planReady.value = true
  }
}

async function refresh(preferred = selected.value) {
  maps.value = (await query('maps')) ?? []
  selected.value = (maps.value.find(m => m.name === preferred) ?? maps.value.find(m => m.name === live.value?.mapName) ?? maps.value[0])?.name ?? ''
  if (page.value !== 'build') await loadMap()
}

function open(next: Page) {
  const fromBuild = page.value === 'build'
  page.value = next
  msg.value = ''
  file.value = undefined
  confirmTrail.value = false
  if (fromBuild && next !== 'build' && nav.value?.connected) run(() => refresh(''))
}

watch(wan.mapping, active => { if (active) open('build') }, { immediate: true })
watch(() => nav.value?.mapping, (m, old) => {
  if (m?.operation === 'import' && !m.pending && m.message && (old?.pending || m.message !== old?.message)) {
    if (m.success) run(async () => { await refresh(); msg.value = m.message })
    else msg.value = m.message
  }
})

function mutate(params: Record<string, unknown>) {
  if (readOnly.value || !planReady.value) return
  run(async () => {
    await wan.rpc('nav_task', { ...params, map: selected.value })
    if (params.op !== 'clear_cost') {
      try { await refresh() }
      catch (err) { throw new Error('底盘已接受修改，刷新失败，请先核对地图：' + String(err)) }
    }
    msg.value = params.op === 'clear_cost'
      ? wan.demo.value ? '模拟清除完成' : '底盘已确认清除代价地图'
      : '已更新「' + selected.value + '」'
  })
}

function importFile() {
  if (!file.value || readOnly.value) return
  const source = file.value
  run(async () => {
    const result = await uploadMap(source, progress => { msg.value = progress })
    file.value = undefined
    if (wan.demo.value) {
      await refresh(result.name)
      msg.value = '已导入演示地图「' + result.name + '」'
    } else msg.value = '地图包已上传，等待底盘确认…'
  })
}

const tryingDefault = ref(false)
watch(() => wan.online.value && !!nav.value && !wan.demo.value, async (ready, _, invalidate) => {
  if (!ready || nav.value?.connected) return
  let current = true
  invalidate(() => { current = false; tryingDefault.value = false })
  tryingDefault.value = true
  msg.value = ''
  try {
    await wan.rpc('nav_query', { op: 'login_default' })
  } catch (err) {
    if (current && !nav.value?.connected) msg.value = String(err)
  } finally {
    if (current) tryingDefault.value = false
  }
}, { immediate: true })

function login() {
  run(async () => {
    await wan.rpc('nav_query', { op: 'login', username: user.value, password: password.value })
    password.value = ''
    relogin.value = false
    await refresh()
  })
}

watch(() => nav.value?.connected, online => {
  if (online && !busy.value) run(refresh)
  if (!online) {
    image.value = ''
    maps.value = []
    selected.value = ''
    plan.value = blank()
    file.value = undefined
    page.value = 'navigate'
    goal.value = undefined
  }
}, { immediate: true })

function pick(event: MouseEvent) {
  const svg = event.currentTarget as SVGSVGElement
  const pt = new DOMPoint(event.clientX, event.clientY).matrixTransform(svg.getScreenCTM()!.inverse())
  const f = floor.value!
  if (pt.x < 0 || pt.x >= f.width || pt.y < 0 || pt.y >= f.height) return
  routeId.value = undefined
  goal.value = {
    x: Math.floor(pt.x),
    y: Math.floor(pt.y),
    angle: 0,
  }
}

function command(op: string) {
  const p = goal.value
  confirmTrail.value = false
  run(async () => {
    await wan.rpc('nav_task', { op, map: selected.value, id: op === 'route' ? routeId.value : p?.id, x: p?.x, y: p?.y,
      angle: p?.angle, road: road.value })
    msg.value = wan.demo.value ? '已执行本地模拟指令' : '底盘已接受指令'
  })
}
</script>

<template>
  <div class="navigation dv-scroll">
    <div class="toolbar">
      <div class="tabs">
        <button class="dv-btn" :class="{ active: !admin }" :disabled="busy || wan.mapping.value || importing" @click="open('navigate')">地图作业</button>
        <button class="dv-btn" :class="{ active: admin }" :disabled="busy || !!nav?.active || importing"
          @click="open(wan.mapping.value || !maps.length || !nav?.tools ? 'build' : 'edit')">建图与管理</button>
      </div>
      <span v-if="!wan.demo.value" class="mono">10.7.5.99</span>
      <span v-if="!wan.online.value">请先连接车辆</span>
      <span v-else-if="nav?.connected" class="dv-pill" :class="live ? 'ok' : 'warn'">
        {{ live ? [live.mapName, wan.mapping.value ? '建图' : (live.robotNavDetailStatusText || live.robotNavActionStatusText)].filter(Boolean).join(' · ') || '已连接' : '等待工作状态' }}
      </span>
      <span v-if="pose && page !== 'build'" class="mono">X {{ Math.round(pose.position.x) }}　Y {{ Math.round(pose.position.y) }}　{{ pose.angle.toFixed(1) }}°</span>
      <button v-if="nav?.connected && page !== 'build'" class="dv-btn dv-btn-sm" :disabled="busy" @click="run(refresh)">刷新地图</button>
      <button v-if="nav?.connected && !wan.demo.value" class="dv-btn dv-btn-sm" @click="relogin = !relogin">重新登录</button>
    </div>
    <div v-if="tryingDefault" role="status">正在登录底盘…</div>
    <form v-else-if="wan.online.value && (!nav?.connected || relogin)" class="toolbar" @submit.prevent="login">
      <input class="dv-input" aria-label="底盘账号" v-model="user" required autocomplete="username" />
      <input class="dv-input" type="password" v-model="password" required placeholder="底盘密码" autocomplete="current-password" />
      <button class="dv-btn dv-btn-ok" :disabled="busy || !wan.online.value">登录底盘</button>
    </form>
    <div class="subnav">
      <button v-if="page === 'debug'" class="dv-btn dv-btn-sm" @click="open('navigate')">← 返回导航任务</button>
      <template v-else>
        <button v-for="(label, key) in (admin ? groups.admin : groups.work)" :key="key"
          :class="{ selected: page === key }"
          :disabled="busy || wan.mapping.value || importing || (!nav?.tools && key !== 'navigate' && key !== 'build')"
          @click="open(key as Page)">{{ label }}</button>
      </template>
      <select v-if="page !== 'build' && page !== 'debug'" v-model="selected" class="dv-select map-name" aria-label="地图"
        :disabled="busy || !maps.length || importing" @change="run(loadMap)">
        <option v-if="!maps.length" value="">暂无地图</option>
        <option v-for="m in maps" :key="m.name" :value="m.name">{{ m.name }}</option>
      </select>
    </div>
    <div v-if="nav?.connected && !nav.tools" role="status">更新车端 robot-link 后可使用地图编辑和调试。</div>
    <div v-if="msg" role="status">{{ msg }}</div>
    <MappingPanel v-if="page === 'build'" :names="maps.map(m => m.name)" :locked="locked" />
    <div v-else-if="page === 'files'" class="files">
      <section class="dv-card">
        <strong>导出地图</strong>
        <p>{{ wan.demo.value ? '将选中的演示地图、点位和线路保存为演示版 JSON。' : '下载底盘原始地图包。擦除地图或导入同名地图前，建议先导出备份。' }}</p>
        <button class="dv-btn" :disabled="!floor || busy" @click="run(() => downloadMap(selected))">导出地图</button>
      </section>
      <section class="dv-card">
        <strong>导入地图</strong>
        <p>{{ wan.demo.value ? '只接受演示版导出的 JSON。同名地图会作为副本导入。' : '选择底盘导出的原始地图包，最大 32 MiB。请先确认同名地图已备份。' }}</p>
        <input ref="picker" hidden type="file" :accept="wan.demo.value ? '.json' : undefined"
          @change="file = picker?.files?.[0]; if (picker) picker.value = ''" />
        <button class="dv-btn" :disabled="readOnly" @click="picker?.click()">选择地图包</button>
        <template v-if="file">
          <span>{{ file.name }}</span>
          <button class="dv-btn dv-btn-ok" :disabled="readOnly" @click="importFile">确认导入</button>
        </template>
        <span v-if="importing">正在导入…</span>
      </section>
    </div>
    <template v-else-if="page !== 'navigate'">
      <MapStudio v-if="floor && (wan.demo.value || image)" :key="page + version" :page="page"
        :plan="plan" :floor="floor" :image="image" :locked="readOnly || !planReady" :current="current" @mutate="mutate" />
      <span v-else>{{ busy ? '正在读取地图…' : '请先新建或导入地图。' }}</span>
    </template>
    <div v-else class="workspace">
      <div class="map dv-card">
        <svg v-if="(wan.demo.value || image) && floor" :viewBox="'0 0 ' + floor.width + ' ' + floor.height"
          :style="{ aspectRatio: floor.width + '/' + floor.height }" @click="pick">
          <DemoFloor v-if="wan.demo.value" />
          <image v-else :href="image" :width="floor.width" :height="floor.height" />
          <polygon v-for="(poly,i) in floor.erased" :key="i" :points="poly.join(' ')" fill="#071935" />
          <polyline v-for="w in plan.walls" :key="'w'+w.id" :points="(w.closed ? [...w.points,w.points[0]] : w.points).join(' ')"
            :fill="w.closed ? '#ff596940' : 'none'" stroke="#ff626e" stroke-width="3" pointer-events="none" />
          <polyline v-if="routeLine" :points="routeLine" fill="none" stroke="#53ecba" stroke-width="4" />
          <polyline v-if="trail" :points="trail" fill="none" stroke="#ffc369" stroke-width="4" />
          <circle v-for="p in points" :key="p.id" :cx="p.x" :cy="p.y" r="6" fill="#076078" stroke="white"
            @click.stop="goal = { ...p }; routeId = undefined"><title>{{ p.pointName }}</title></circle>
          <g v-if="goal" :transform="`translate(${goal.x} ${goal.y}) rotate(${goal.angle})`">
            <circle r="10" fill="#f8952370" stroke="#c34400" stroke-width="3" />
            <path d="M0 0 H24 l-6 -5 M24 0 l-6 5" stroke="#c34400" stroke-width="3" fill="none"/>
          </g>
          <path v-if="pose" :transform="`translate(${pose.position.x} ${pose.position.y}) rotate(${pose.angle})`"
            d="M16 0 L-11 -10 L-6 0 L-11 10Z" fill="#007bff" stroke="white" stroke-width="2" />
        </svg>
        <span v-else>{{ busy ? '正在读取地图…' : nav?.connected ? '暂无可用地图，请先建图' : '登录底盘后可在地图上选点' }}</span>
      </div>
      <aside class="dv-card">
        <button v-if="current && nav?.tools" class="dv-btn dv-btn-sm" @click="open('debug')">导航调试 →</button>
        <button v-if="!current" class="dv-btn" :disabled="locked || !floor || nav?.active" @click="command('switch')">切换到这张地图</button>
        <template v-if="plan.routes.length">
          <strong>巡航路径</strong>
          <select class="dv-select" aria-label="巡航路径" v-model="routeId" @change="goal = undefined">
            <option :value="undefined">单点导航</option>
            <option v-for="r in plan.routes" :key="r.id" :value="r.id">{{ r.pathName }}</option>
          </select>
        </template>
        <template v-if="!route">
        <strong>目标点</strong>
        <select class="dv-select" aria-label="预设点" :disabled="!points.length" :value="goal?.id ?? ''" @change="goal = points.find(p => String(p.id) === ($event.target as HTMLSelectElement).value)">
          <option value="">地图选点</option>
          <option v-for="p in points" :key="p.id" :value="p.id">{{ p.pointName }}</option>
        </select>
        <template v-if="goal">
          <span class="mono">X {{ goal.x }}　Y {{ goal.y }}</span>
          <label>航向 ° <input class="dv-input" type="number" min="0" max="359.99" step="0.1" :disabled="goal.id != null" v-model.number="goal.angle" /></label>
          <button class="dv-btn dv-btn-sm" :disabled="locked || !current || nav?.active" @click="command('init')">以此点初始化定位</button>
        </template>
        <label><input type="checkbox" v-model="road" /> 沿路网行驶</label>
        <button class="dv-btn dv-btn-ok" :disabled="locked || !goal || !pose || nav?.active"
          @click="command(goal?.id == null ? 'goal' : 'point')">开始导航</button>
        </template>
        <button v-else class="dv-btn dv-btn-ok" :disabled="locked || !pose || nav?.active" @click="command('route')">开始路径巡航</button>
        <template v-if="!route && current && !nav?.active && (wan.demo.value ? (floor?.trace?.length ?? 0) > 1 : nav?.mapping)">
          <button v-if="!confirmTrail" class="dv-btn" :disabled="locked || !pose" @click="confirmTrail = true">沿建图路径巡航</button>
          <template v-else>
            <span>沿「{{ selected }}」的建图路径行驶一次？</span>
            <div class="pair">
              <button class="dv-btn dv-btn-ok" :disabled="locked || !pose" @click="command('trail')">确认巡航</button>
              <button class="dv-btn" @click="confirmTrail = false">取消</button>
            </div>
          </template>
        </template>
        <div class="pair">
          <button class="dv-btn" :disabled="locked || !nav?.active" @click="command('pause')">暂停</button>
          <button class="dv-btn" :disabled="locked || !nav?.active" @click="command('resume')">继续</button>
        </div>
        <button class="dv-btn dv-btn-danger" :disabled="!wan.controlling.value || !nav?.connected" @click="command('stop')">停止导航</button>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.navigation { height: 100%; display: flex; flex-direction: column; gap: 14px; padding: 8px; font-size: 14px; }
.toolbar { display: flex; gap: 14px; align-items: center; flex-wrap: wrap; }
.tabs { display: flex; gap: 6px; }
.subnav { display: flex; gap: 20px; align-items: center; border-bottom: 1px solid #165076; padding-bottom: 7px; }
.subnav button:not(.dv-btn) { background: none; border: 0; color: var(--text-dim); padding: 8px 7px; cursor: pointer; }
.subnav button.selected { color: var(--cyan-bright); box-shadow: 0 2px var(--cyan-bright); font-weight: 700; }
.subnav button:disabled:not(.selected) { opacity: .5; cursor: not-allowed; }
.map-name { margin-left: auto; max-width: 220px; }
.files { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; }
.files section { display: flex; flex-direction: column; align-items: start; gap: 16px; padding: 22px; overflow-wrap: anywhere; }
.files p { margin: 0; line-height: 1.7; color: var(--text-dim); }
.toolbar input { width: 170px; }
.workspace { flex: 1; display: grid; grid-template-columns: minmax(0,1fr) 226px; gap: 14px; min-height: 430px; }
.map { position: relative; display: grid; place-items: center; color: var(--text-dim); overflow: hidden; }
svg { position: absolute; width: 100%; max-height: 100%; height: auto; cursor: crosshair; }
circle { cursor: pointer; }
aside { display: flex; flex-direction: column; padding: 14px; gap: 12px; overflow-y: auto; }
strong { color: var(--cyan-bright); }
aside input[type=number] { width: 106px; }
.pair { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
[role=status] { color: var(--warn); }
</style>
