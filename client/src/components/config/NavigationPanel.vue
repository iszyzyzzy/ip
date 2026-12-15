<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import FloorPlan from '@/components/DemoFloor.vue'
import MappingPanel from './MappingPanel.vue'
import { demoEnabled, useWanClient } from '@/lib/wan-client'

const DemoFloor = demoEnabled ? FloorPlan : undefined

type Point = { id?: number, pointName?: string, x: number, y: number, angle: number }
type Floor = { name: string, width: number, height: number, trace?: Point[] }
const wan = useWanClient()
const nav = computed(() => wan.snapshot.value?.nav)
const live = computed(() => nav.value?.work)
const user = ref('admin')
const password = ref('')
const relogin = ref(false)
const busy = ref(false)
const msg = ref('')
const maps = ref<Floor[]>([])
const selected = ref('')
const floor = computed(() => maps.value.find(m => m.name === selected.value))
const current = computed(() => !!floor.value && live.value?.mapName === selected.value)
const pose = computed(() => current.value ? nav.value?.pose : null)
const points = ref<Point[]>([])
const image = ref('')
const goal = ref<Point>()
const road = ref(false)
const locked = computed(() => !wan.controlling.value || wan.stateExpired.value || busy.value || !!wan.state.value?.teaching_mask)
const building = ref(false)
const confirmTrail = ref(false)
const trail = computed(() => floor.value?.trace?.map(p => p.x + ',' + p.y).join(' '))
watch(wan.mapping, active => {
  if (active) building.value = true
}, { immediate: true })

function openNavigation() {
  building.value = false
  if (nav.value?.connected) run(refresh)
}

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
  points.value = []
  goal.value = undefined
  if (!floor.value) return
  if (!wan.demo.value) image.value = 'data:image/png;base64,' + await query('image')
  points.value = (await query('points')) ?? []
}

async function refresh() {
  maps.value = (await query('maps')) ?? []
  selected.value = (maps.value.find(m => m.name === live.value?.mapName) ?? maps.value[0])?.name ?? ''
  if (!building.value) await loadMap()
}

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
    points.value = []
    goal.value = undefined
  }
}, { immediate: true })

function pick(event: MouseEvent) {
  const svg = event.currentTarget as SVGSVGElement
  const pt = new DOMPoint(event.clientX, event.clientY).matrixTransform(svg.getScreenCTM()!.inverse())
  const f = floor.value!
  if (pt.x < 0 || pt.x >= f.width || pt.y < 0 || pt.y >= f.height) return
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
    await wan.rpc('nav_task', { op, map: selected.value, id: p?.id, x: p?.x, y: p?.y,
      angle: p?.angle, road: road.value })
    msg.value = wan.demo.value ? '本地模拟直线移动' : '底盘已接受指令'
  })
}
</script>

<template>
  <div class="navigation dv-scroll">
    <div class="toolbar">
      <div class="tabs">
        <button class="dv-btn" :class="{ active: !building }" :disabled="busy || wan.mapping.value" @click="openNavigation">地图导航</button>
        <button class="dv-btn" :class="{ active: building }" :disabled="busy || !!nav?.active"
          @click="building = true; msg = ''">地图构建</button>
      </div>
      <span v-if="!wan.demo.value" class="mono">10.7.5.99</span>
      <span v-if="!wan.online.value">请先连接车辆</span>
      <span v-else-if="nav?.connected" class="dv-pill" :class="live ? 'ok' : 'warn'">
        {{ live ? [live.mapName, wan.mapping.value ? '建图' : (live.robotNavDetailStatusText || live.robotNavActionStatusText)].filter(Boolean).join(' · ') || '已连接' : '等待工作状态' }}
      </span>
      <span v-if="pose" class="mono">X {{ Math.round(pose.position.x) }}　Y {{ Math.round(pose.position.y) }}　{{ pose.angle.toFixed(1) }}°</span>
      <button v-if="nav?.connected && !building" class="dv-btn dv-btn-sm" :disabled="busy" @click="run(refresh)">刷新地图</button>
      <button v-if="nav?.connected && !wan.demo.value" class="dv-btn dv-btn-sm" @click="relogin = !relogin">重新登录</button>
    </div>
    <form v-if="!nav?.connected || relogin" class="toolbar" @submit.prevent="login">
      <input class="dv-input" aria-label="底盘账号" v-model="user" required autocomplete="username" />
      <input class="dv-input" type="password" v-model="password" required placeholder="底盘密码" autocomplete="current-password" />
      <button class="dv-btn dv-btn-ok" :disabled="busy || !wan.online.value">登录底盘</button>
    </form>
    <div v-if="msg" role="status">{{ msg }}</div>
    <MappingPanel v-if="building" :names="maps.map(m => m.name)" :locked="locked" />
    <div v-else class="workspace">
      <div class="map dv-card">
        <svg v-if="(wan.demo.value || image) && floor" :viewBox="'0 0 ' + floor.width + ' ' + floor.height"
          :style="{ aspectRatio: floor.width + '/' + floor.height }" @click="pick">
          <DemoFloor v-if="wan.demo.value" />
          <image v-else :href="image" :width="floor.width" :height="floor.height" />
          <polyline v-if="trail" :points="trail" fill="none" stroke="#ffc369" stroke-width="4" />
          <circle v-for="p in points" :key="p.id" :cx="p.x" :cy="p.y" r="6" fill="#076078" stroke="white"
            @click.stop="goal = { ...p }"><title>{{ p.pointName }}</title></circle>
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
        <strong>地图与定位</strong>
        <select v-model="selected" class="dv-select" aria-label="地图" :disabled="busy" @change="run(loadMap)">
          <option v-for="m in maps" :key="m.name" :value="m.name">{{ m.name }}</option>
        </select>
        <button v-if="!current" class="dv-btn" :disabled="locked || !floor || nav?.active" @click="command('switch')">切换到这张地图</button>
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
        <label v-if="!wan.demo.value"><input type="checkbox" v-model="road" /> 沿路网行驶</label>
        <button class="dv-btn dv-btn-ok" :disabled="locked || !goal || !pose || nav?.active"
          @click="command(goal?.id == null ? 'goal' : 'point')">开始导航</button>
        <template v-if="current && !nav?.active && (wan.demo.value ? (floor?.trace?.length ?? 0) > 1 : nav?.mapping)">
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
