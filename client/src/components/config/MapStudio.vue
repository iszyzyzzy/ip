<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef } from 'vue'
import { useWanClient } from '@/lib/wan-client'
import { errorText } from '@/lib/display'
import type { Editor, Floor, Graph, Plan, StopPoint, XY } from '@/lib/map-files'
import MapViewport from './MapViewport.vue'

const props = defineProps<{ page: Editor, floor: Floor, image: string, plan: Plan, locked: boolean, current: boolean }>()
const emit = defineEmits<{ mutate: [params: Record<string,unknown>] }>()
const wan = useWanClient()
const nav = computed(() => wan.snapshot.value?.nav)
const pose = computed(() => props.current ? nav.value?.pose : undefined)
const title = { edit:'虚拟墙与擦除', point:'点位', route:'路径', road:'路网', debug:'导航诊断' }
const kinds = { '0':'普通', '1':'充电', '2':'驻车', '3':'待梯', '4':'乘梯', Z:'通用' }
const tool = ref<'line'|'polygon'|'erase'>('line')
const id = ref<number>()
const name = ref('')
const sn = ref('')
const nextCode = computed(() => {
  const point = props.page === 'point'
  const codes = new Set(point ? props.plan.points.map(p => p.pointSn) : props.plan.routes.map(r => r.pathSn))
  const prefix = point ? 'P' : 'R'
  let n = 1
  while (codes.has(prefix + n)) n++
  return prefix + n
})
const code = computed(() => sn.value.trim() || nextCode.value)
const note = ref('')
const kind = ref('0')
const vertices = ref<XY[]>([])
const heading = ref(0)
const order = ref<string[]>([])
const edges = ref<[string,string][]>([])
const source = ref('')
const both = ref(true)
const confirm = ref('')
const closed = computed(() => tool.value !== 'line')
const lookup = computed(() => new Map(props.plan.points.map(p => [p.pointSn, p])))
const label = (code:string) => lookup.value.get(code)?.pointName ?? '缺失：' + code
const items = computed(() => {
  const p = props.plan
  switch (props.page) {
    case 'point': return p.points.map(x => ({ id:x.id, text:x.pointName }))
    case 'route': return p.routes.map(x => ({ id:x.id, text:x.pathName }))
    case 'road': return p.roads.map(x => ({ id:x.id, text:x.remark || '路网 ' + x.id }))
    default: return p.walls.map(x => ({ id:x.id, text:x.remark || (x.closed ? '围栏 ' : '虚拟墙 ') + x.id }))
  }
})

function select(key?: number) {
  id.value = key
  note.value = name.value = sn.value = source.value = confirm.value = ''
  vertices.value = []
  order.value = []
  edges.value = []
  tool.value = 'line'
  kind.value = '0'
  heading.value = 0
  if (key == null) return
  const p = props.plan
  if (props.page === 'edit') {
    const w = p.walls.find(w => w.id === key)!
    note.value = w.remark
    tool.value = w.closed ? 'polygon' : 'line'
    vertices.value = w.points.map(pt => [...pt])
  } else if (props.page === 'point') {
    const point = p.points.find(v => v.id === key)!
    name.value = point.pointName
    sn.value = point.pointSn
    kind.value = String(point.type)
    note.value = point.remark ?? ''
    vertices.value = [[point.x, point.y]]
    heading.value = point.angle
  } else if (props.page === 'route') {
    const route = p.routes.find(r => r.id === key)!
    name.value = route.pathName
    sn.value = route.pathSn
    order.value = [...route.points]
    note.value = route.remark ?? ''
  } else if (props.page === 'road') {
    const road = p.roads.find(r => r.id === key)!
    note.value = road.remark ?? ''
    for (const [a, links] of Object.entries(road.graph)) {
      for (const b of Object.keys(links)) edges.value.push([a,b])
    }
  }
}

function choosePoint(p: StopPoint) {
  confirm.value = ''
  const key = p.pointSn
  if (props.page === 'point') select(p.id)
  if (props.page === 'route' && order.value.at(-1) !== key) order.value.push(key)
  if (props.page !== 'road') return
  if (!source.value) { source.value = key; return }
  const add = (a:string,b:string) => {
    if (a !== b && !edges.value.some(([u,v]) => u===a && v===b)) edges.value.push([a,b])
  }
  add(source.value,key)
  if (both.value) add(key,source.value)
  source.value = ''
}

function pick(pt:XY) {
  confirm.value = ''
  if (props.page === 'edit') {
    if (String(vertices.value.at(-1)) !== String(pt)) vertices.value.push(pt)
  } else if (props.page === 'point') vertices.value = [pt]
}
function move(i:number, pt:XY) {
  confirm.value = ''
  vertices.value[i] = pt
}
function reorder(i:number, delta:number) {
  order.value.splice(i+delta, 0, order.value.splice(i,1)[0])
}
const referenced = computed(() => props.page === 'point' && id.value != null && (
  props.plan.routes.some(r => r.points.includes(sn.value)) ||
  props.plan.roads.some(r => Object.entries(r.graph).some(([a,links]) => a === sn.value || Object.hasOwn(links,sn.value)))))
const issue = computed(() => {
  if (props.page === 'edit') {
    const pts = vertices.value
    if (new Set(pts.map(String)).size < (closed.value ? 3 : 2)) return closed.value ? '在地图上点选至少三个顶点，自动闭合。' : '在地图上依次点选折线顶点，可拖动修改。'
    if (closed.value && !pts.reduce((sum,[x,y],i) => {
      const [a,b] = pts[(i+1)%pts.length]
      return sum + x*b - y*a
    },0)) return '请选择有面积的区域'
  }
  if (props.page === 'point') {
    if (!vertices.value.length) return '点击地图放置点位，拖动圆点调整位置。'
    if (!Number.isFinite(heading.value) || heading.value<0 || heading.value>=360) return '朝向须在 0° 至 360° 之间'
  }
  if (props.page === 'route' && order.value.length<2) return '按经过顺序点击地图上的点位，至少选择两个。'
  if (props.page === 'road' && !edges.value.length) return '依次选择起点和终点，建立连接。'
  if ([...order.value,...edges.value.flat()].some(key => !lookup.value.has(key))) return '请先移除缺失的点位。'
  if (props.page === 'point' || props.page === 'route') {
    if (!name.value.trim()) return '请填写名称'
    const used = props.page === 'point' ? props.plan.points.some(p=>p.id!==id.value && p.pointSn===code.value)
      : props.plan.routes.some(r=>r.id!==id.value && r.pathSn===code.value)
    if (used) return '编号已使用'
  }
  return ''
})

function save() {
  if (props.locked || issue.value) return
  const common = {id:id.value, remark:note.value.trim()}
  if (props.page === 'edit') {
    if (tool.value === 'erase') { confirm.value = 'erase'; return }
    emit('mutate',{...common, op:id.value == null ? 'wall_add':'wall_update', closed:closed.value, points:vertices.value})
  } else if (props.page === 'point') {
    const [x,y] = vertices.value[0]
    emit('mutate',{...common, op:'point_save', pointName:name.value.trim(), pointSn:code.value, type:kind.value, x,y,angle:heading.value})
  } else if (props.page === 'route') {
    emit('mutate',{...common, op:'route_save', pathName:name.value.trim(), pathSn:code.value, points:order.value})
  } else if (props.page === 'road') {
    const graph: Graph = Object.create(null)
    for (const [a,b] of edges.value) {
      const p = lookup.value.get(a)!, q = lookup.value.get(b)!
      graph[a] ??= Object.create(null)
      graph[a][b] = Math.round(Math.hypot(q.x-p.x,q.y-p.y))
    }
    emit('mutate',{...common, op:'road_save',graph})
  }
}
function accept() {
  if (confirm.value === 'clear_cost' && !parked.value) return
  emit('mutate', { op:confirm.value, id:id.value, points:vertices.value })
  confirm.value = ''
}
const segments = computed(() => {
  const pairs = props.page === 'road' ? edges.value : order.value.slice(1).map((b,i)=>[order.value[i],b])
  return pairs.flatMap(([a,b]) => {
    const u=lookup.value.get(a), v=lookup.value.get(b)
    if (!u || !v) return []
    return [{ u,v, angle:Math.atan2(v.y-u.y,v.x-u.x)*180/Math.PI }]
  })
})

const sensors = [
  {key:'front',label:'前置雷达',color:'#5ffdd8'},
  {key:'back',label:'后置雷达',color:'#ffba52'},
  {key:'camera',label:'前摄像头',color:'#eb8bff'},
]
const enabled = ref(sensors.map(s=>s.key))
const cloud = shallowRef<Record<string, XY[]>>({})
const error = ref('')
const debug = ref<HTMLElement>()
const parked = computed(() => {
  const c = wan.state.value?.devices.chassis
  return props.current && c?.mode?.mode === 3 && !c.mode.switching &&
    c.motion?.speed_m_s === 0 && c.motion?.yaw_rate_rad_s === 0 &&
    (wan.demo.value || (c.feedback_age_ms?.motion < 300 && c.feedback_age_ms?.mode < 300))
})
let stopped = false
let timer = 0
async function poll() {
  if (props.current && !document.hidden && debug.value?.getClientRects().length && !wan.stateExpired.value) {
    try {
      cloud.value = await wan.rpc('nav_query',{op:'laser'})
      error.value = ''
    } catch (e) { cloud.value = {}; error.value = errorText(e) }
  } else cloud.value = {}
  if (!stopped) timer = window.setTimeout(poll,1000)
}
onMounted(() => { if (props.page === 'debug') void poll() })
onUnmounted(() => { stopped=true; clearTimeout(timer) })
const dots = computed(() => sensors.map(s => ({ ...s,
  path: cloud.value[s.key]?.map(([x,y])=>'M'+x+' '+y+'h.01').join('') })))
</script>

<template>
  <div class="studio">
    <MapViewport :hide-labels="page !== 'edit'" :floor="floor" :image="image" @pick="pick" @move="move" v-slot="{ unit }">
      <g :stroke-width="3*unit" fill="none">
        <template v-for="w in plan.walls" :key="w.id">
          <polyline v-if="page!=='edit' || w.id!==id" :points="(w.closed ? [...w.points,w.points[0]] : w.points).join(' ')"
            stroke="#ff657b" :fill="w.closed ? '#ff657b44':'none'"/>
        </template>
        <template v-if="page==='edit'">
          <polyline :points="(closed && vertices.length ? [...vertices,vertices[0]] : vertices).join(' ')"
            stroke="#ffbc54" :fill="closed?'#ffbc543d':'none'" :stroke-dasharray="6*unit"/>
          <circle v-for="([x,y],i) in vertices" :key="i" :cx="x" :cy="y" :r="6*unit" :data-handle="i"
            stroke="white" fill="#ce6d0c" style="cursor:move"/>
        </template>
        <g v-for="({u,v,angle},i) in segments" :key="i" stroke="#2cdbba">
          <line :x1="u.x" :y1="u.y" :x2="v.x" :y2="v.y"/>
          <path :transform="`translate(${.36*u.x+.64*v.x} ${.36*u.y+.64*v.y}) rotate(${angle}) scale(${unit})`"
            d="M-5 -6L3 0L-5 6" stroke-width="3"/>
        </g>
      </g>
      <g v-if="page==='debug' && current">
        <template v-for="layer in dots" :key="layer.key">
          <path v-if="enabled.includes(layer.key)" :d="layer.path" fill="none" stroke-linecap="round"
            :stroke="layer.color" :stroke-width="3.5*unit"/>
        </template>
      </g>
      <g v-if="page!=='edit'">
        <template v-for="p in plan.points" :key="p.id">
          <g v-if="page!=='point' || p.id!==id" :transform="`translate(${p.x} ${p.y}) scale(${unit})`" class="pin"
            @pointerdown.stop @click.stop="choosePoint(p)">
            <circle r="9" :fill="source===p.pointSn ? '#df790e' : '#04628e'" stroke="white" stroke-width="2"/>
            <path d="M0 0H14" stroke="#fff" stroke-width="2" :transform="'rotate('+p.angle+')'"/>
            <text y="-15" text-anchor="middle">{{ p.pointName }}</text>
          </g>
        </template>
      </g>
      <g v-if="page==='point' && vertices.length" :transform="`translate(${vertices[0].join(' ')}) scale(${unit}) rotate(${heading || 0})`">
        <circle data-handle="0" r="10" fill="#d57d0a" stroke="white" stroke-width="2" style="cursor:move" />
        <path d="M0 0 H32 l-7 -6 M32 0 l-7 6" stroke="#ffbf58" stroke-width="3" fill="none" pointer-events="none"/>
      </g>
      <path v-if="pose" :transform="`translate(${pose.position.x} ${pose.position.y}) rotate(${pose.angle}) scale(${unit})`"
        d="M16 0 L-11 -10 L-6 0 L-11 10Z" fill="#007bff" stroke="white" stroke-width="2" pointer-events="none" />
    </MapViewport>

    <aside ref="debug" class="dv-card dv-scroll">
      <strong>{{ title[page] }}</strong>
      <template v-if="page==='debug'">
        <small>{{ wan.demo.value ? '模拟点云 · 展厅边界' : '实时点云 · 约每秒更新一次' }}</small>
        <label v-for="s in sensors" :key="s.key" :style="{color:s.color}">
          <input type="checkbox" v-model="enabled" :value="s.key" />
          {{ s.label }}　{{ cloud[s.key] ? cloud[s.key].length+' 点' : '无数据' }}
        </label>
        <small v-if="error">{{ error }}</small>
        <button v-if="nav?.active" class="dv-btn dv-btn-danger" :disabled="!wan.controlling.value" @click="wan.rpc('nav_task',{op:'stop'}).catch(e=>error=errorText(e))">停止导航</button>
        <hr/>
        <strong>代价地图</strong>
        <small>用于清理残留的临时障碍代价，不修改已保存的地图。请先停止导航并确认车辆静止。</small>
        <button class="dv-btn dv-btn-warn" :disabled="locked || !parked" @click="confirm='clear_cost'">清除代价地图</button>
        <small v-if="!parked">等待当前地图上的静止驻车反馈</small>
      </template>
      <template v-else>
        <select class="dv-select" aria-label="已有记录" :value="id ?? ''" @change="select(($event.target as HTMLSelectElement).value ? Number(($event.target as HTMLSelectElement).value) : undefined)">
          <option value="">＋ 新建{{ page==='edit' ? '虚拟墙' : title[page] }}</option>
          <option v-for="item in items" :value="item.id" :key="item.id">{{ item.text }}</option>
        </select>
        <template v-if="page==='edit'">
          <div class="row">
            <button v-for="(label,k) in {line:'折线墙',polygon:'围栏',erase:'擦除'}" :key="k"
              :class="{active:tool===k}" class="dv-btn dv-btn-sm" @click="select(); tool=k">{{ label }}</button>
          </div>
          <small v-if="tool==='erase'">仅圈选需要清理的噪点。建议先导出地图备份。</small>
          <div class="row">
            <button class="dv-btn dv-btn-sm" :disabled="!vertices.length" @click="vertices.pop(); confirm=''">撤销末点</button>
            <button class="dv-btn dv-btn-sm" @click="vertices=[]; confirm=''">重新绘制</button>
          </div>
        </template>
        <template v-if="page==='point' || page==='route'">
          <input class="dv-input" aria-label="名称" placeholder="名称" v-model="name"/>
          <input class="dv-input" aria-label="编号" :placeholder="'自动编号：'+nextCode" v-model="sn" :disabled="id!=null" />
        </template>
        <template v-if="page==='point'">
          <select class="dv-select" v-model="kind" aria-label="点位类型">
            <option v-for="(label,k) in kinds" :key="k" :value="String(k)">{{ label }}点</option>
          </select>
          <span v-if="vertices.length" class="mono">X {{ vertices[0][0] }}　Y {{ vertices[0][1] }}</span>
          <label>朝向 ° <input class="dv-input" v-model.number="heading" type="number" min="0" max="359.99" step=".1"/></label>
          <input type="range" v-model.number="heading" min="0" max="359.9" step=".1" aria-label="点位朝向"/>
        </template>
        <template v-if="page==='road'">
          <label><input v-model="both" type="checkbox" /> 新增双向连接</label>
          <small>{{ source ? '起点：'+label(source)+'，请选择终点' : '按起点、终点顺序选择，权重按图上距离计算。' }}</small>
        </template>
        <select v-if="page==='route' || page==='road'" class="dv-select" aria-label="添加点位" :disabled="!plan.points.length"
          @change="choosePoint(plan.points[($event.target as HTMLSelectElement).selectedIndex-1]); ($event.target as HTMLSelectElement).selectedIndex=0">
          <option disabled selected>{{ plan.points.length ? '选择点位…' : '请先添加点位' }}</option>
          <option v-for="p in plan.points" :key="p.id" :value="p.id">{{ p.pointName }}</option>
        </select>
        <div class="line" v-for="(code,i) in order" :key="i">
          <span>{{ i+1 }}. {{ label(code) }}</span>
          <button :disabled="!i" @click="reorder(i,-1)" title="上移">↑</button>
          <button :disabled="i===order.length-1" @click="reorder(i,1)" title="下移">↓</button>
          <button @click="order.splice(i,1)" title="移除点">×</button>
        </div>
        <div class="line" v-for="([a,b],i) in edges" :key="a+'-'+b">
          <span>{{ label(a) }} → {{ label(b) }}</span>
          <button @click="edges.splice(i,1)" title="移除连接">×</button>
        </div>
        <input v-if="tool!=='erase'" class="dv-input" placeholder="备注" v-model="note"/>
        <small v-if="locked">只读 · 请取得控制并结束导航、动作和示教。</small>
        <small v-else-if="issue">{{ issue }}</small>
        <button class="dv-btn dv-btn-ok" :disabled="locked || !!issue" @click="save">
          {{ tool==='erase' ? '擦除选区' : '保存'+(page==='edit' ? '虚拟墙' : title[page]) }}
        </button>
        <button v-if="id!=null" class="dv-btn dv-btn-sm" :disabled="locked || referenced"
          @click="confirm=(page==='edit' ? 'wall':page)+'_delete'">删除记录</button>
        <small v-if="referenced">此点已被引用。移除引用后可删除；移动后请重新保存关联路网，更新距离。</small>
      </template>
      <template v-if="confirm">
        <span class="warn">{{ confirm==='clear_cost' ? '确认底盘已静止，清除当前代价地图？' : confirm==='erase' ? '将修改底盘保存的地图，确认擦除选区？' : '确认删除这条记录？' }}</span>
        <div class="row">
          <button class="dv-btn dv-btn-danger" :disabled="locked || (confirm==='clear_cost' && !parked)" @click="accept">确认执行</button>
          <button class="dv-btn" @click="confirm=''">取消</button>
        </div>
      </template>
    </aside>
  </div>
</template>

<style scoped>
.studio { flex:1; display:grid; grid-template-columns: minmax(0,1fr) 266px; gap:14px; min-height:405px; }
aside { display:flex; flex-direction:column; gap:12px; padding:15px; overflow-y:auto; }
aside > * { flex-shrink: 0; }
strong { color:var(--cyan-bright); }
small { color:var(--text-dim); font-size:13px; line-height:1.65; }
.warn { color:var(--warn); }
.row, .line { display:flex; gap:6px; align-items:center; }
.line span { margin-right:auto; overflow-wrap:anywhere; }
.line button { border:1px solid #17619a; background:#073263; color:white; padding:3px 7px; cursor:pointer; }
.row button { flex:1; }
input[type=number] { width:96px; }
.pin { cursor:pointer; }
.pin:hover circle { fill:#db7e16; }
text { font-size:15px; fill:white; stroke:#03132a; stroke-width:4px; paint-order:stroke; }
hr { width:100%; border:0; border-top:1px solid #165076; }
</style>
