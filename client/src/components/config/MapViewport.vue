<script setup lang="ts">
import { computed, ref } from 'vue'
import FloorPlan from '@/components/DemoFloor.vue'
import { demoEnabled } from '@/lib/wan-client'
import type { Floor, XY } from '@/lib/map-files'

const props = defineProps<{ floor: Floor, image: string, hideLabels: boolean }>()
const emit = defineEmits<{ pick: [pt: XY], move: [index: number, pt: XY] }>()
const DemoFloor = demoEnabled ? FloorPlan : undefined
const svg = ref<SVGSVGElement>()
const zoom = ref(1)
const x = ref(0), y = ref(0)
const width = computed(() => props.floor.width / zoom.value)
const height = computed(() => props.floor.height / zoom.value)
let down: { start: DOMPoint, x: number, y: number, handle?: number, drag: boolean } | undefined

function position(e: MouseEvent) {
  return new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.value!.getScreenCTM()!.inverse())
}
function bound(n: number, limit: number) {
  return Math.min(Math.max(0, n), limit)
}
function scale(factor: number, event?: WheelEvent) {
  const pos = event ? position(event) : { x: x.value + width.value/2, y: y.value + height.value/2 }
  const prev = zoom.value
  zoom.value = Math.min(16, Math.max(1, prev*factor))
  x.value = bound(pos.x - (pos.x-x.value)*prev/zoom.value, props.floor.width-width.value)
  y.value = bound(pos.y - (pos.y-y.value)*prev/zoom.value, props.floor.height-height.value)
}
function start(e: PointerEvent) {
  if (e.button !== 0) return
  const handle = (e.target as SVGElement).getAttribute('data-handle')
  down = { start: position(e), x:e.clientX, y:e.clientY, drag:false, handle:handle == null ? undefined : Number(handle) }
  svg.value!.setPointerCapture(e.pointerId)
}
function grid(p: DOMPoint): XY {
  return [bound(Math.round(p.x),props.floor.width-1), bound(Math.round(p.y),props.floor.height-1)]
}
function move(e: PointerEvent) {
  if (!down || (!down.drag && Math.hypot(e.clientX-down.x, e.clientY-down.y)<4)) return
  down.drag = true
  const p = position(e)
  if (down.handle != null) emit('move',down.handle,grid(p))
  else {
    x.value = bound(x.value + down.start.x-p.x, props.floor.width-width.value)
    y.value = bound(y.value + down.start.y-p.y, props.floor.height-height.value)
  }
}
function finish() {
  if (down && !down.drag && down.handle == null) {
    const p = down.start
    if (p.x>=0 && p.x<props.floor.width && p.y>=0 && p.y<props.floor.height) emit('pick',grid(p))
  }
  down = undefined
}
</script>

<template>
  <div class="viewport dv-card">
    <svg ref="svg" :viewBox="[x,y,width,height].join(' ')" @wheel.prevent="scale($event.deltaY<0 ? 1.25 : .8,$event)"
      @pointerdown="start" @pointermove="move" @pointerup="finish" @pointercancel="down = undefined">
      <image v-if="image" :href="image" :width="floor.width" :height="floor.height"/>
      <DemoFloor v-else-if="demoEnabled" :hide-labels="hideLabels"/>
      <polygon v-for="(poly,i) in floor.erased" :key="i" :points="poly.join(' ')" fill="#071935" />
      <slot :unit="Math.max(width / 750, height / 560)" />
    </svg>
    <div class="tools">
      <button class="dv-btn dv-btn-sm" aria-label="缩小地图" @click="scale(.67)">−</button>
      <button class="dv-btn dv-btn-sm" title="还原地图" @click="scale(0)">{{ Math.round(zoom*100) }}%</button>
      <button class="dv-btn dv-btn-sm" aria-label="放大地图" @click="scale(1.5)">+</button>
    </div>
  </div>
</template>
<style scoped>
.viewport { position:relative; overflow:hidden; min-height: 350px; }
svg { position:absolute; inset:0; width:100%; height:100%; touch-action:none; cursor:crosshair; }
.tools { display:flex; position:absolute; left:10px; top:10px; gap:4px; }
</style>
