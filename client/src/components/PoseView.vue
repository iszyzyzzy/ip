<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue'
import { RotateCcw } from 'lucide-vue-next'
import {
  DirectionalLight, DoubleSide, HemisphereLight, MathUtils, Mesh, MeshStandardMaterial, type Object3D,
  OrthographicCamera, Raycaster, Scene, Vector2, Vector3, WebGLRenderer,
} from 'three'
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js'
import frameUrl from '@/assets/robot.glb?url'
import shellUrl from '../../../model/IP-Shell.glb?url'
import { type EyeState, loadEyeLayers, mountEyes } from '@/lib/eye-screen'
import { indices, type ArmSide } from '@/lib/joints'
import type { Pose } from '@/lib/pose'

const props = defineProps<{
  pose: Pose
  direct?: boolean
  eyes?: EyeState
  focus?: ArmSide | 'head' | 'waist'
  showFrameSwitch?: boolean
  selected?: number
  disabled?: boolean
  inactive?: boolean
  lockedJoints?: boolean[]
}>()
const emit = defineEmits<{
  select: [index: number]
  joint: [index: number, radians: number]
  turn: [radians: number]
  look: [yaw: number, pitch: number]
}>()

const canvas = ref<HTMLCanvasElement>()
const error = ref('')
const handles = ref<{ x: number, y: number, length: number, angle: number }[]>([])
const scene = new Scene()
const camera = new OrthographicCamera(-1, 1, 1, -1, 0.01, 8)
const center = new Vector3()
const ray = new Raycaster()
const shell = ref(true)
const loading = ref(false)
const parts = new Map<string, Object3D>()
const armMeshes = new Map<Mesh, { owner: string, material: MeshStandardMaterial }>()
const highlight = new MeshStandardMaterial({ color: 0xffc476, emissive: 0x783200 })
const axes = new Map<string, Vector3>()
let model: Object3D | undefined
let renderer: WebGLRenderer | undefined
let screens: ReturnType<typeof mountEyes> | undefined
let observer: ResizeObserver
let azimuth = 0
let elevation = 0
let width = 0
let height = 0
let frame = 0

function armSide() {
  return props.focus === 'left_arm' ? 1 : props.focus === 'right_arm' ? -1 : 0
}

function reset() {
  const side = armSide()
  if (shell.value) {
    azimuth = side ? side * 0.53 : props.focus ? 0 : 0.28
    elevation = side ? 0.09 : props.focus ? 0.035 : 0.095
    center.set(side * 0.055, side ? 1.002 : props.focus === 'waist' ? 0.725 : props.focus ? 1.16 : 0.726, 0)
  } else {
    azimuth = side ? side * 0.68 : props.focus ? -0.054 : 0.42
    elevation = side ? 0.14 : props.focus ? 0.07 : 0.21
    center.set(side * 0.108, side ? -0.127 : props.focus ? 0.135 : -0.36, 0)
  }
  camera.zoom = 1
  draw()
}

function project(point: Vector3) {
  const v = point.project(camera)
  return new Vector2((1 + v.x) * width / 2, (1 - v.y) * height / 2)
}

// 编号放在手臂外侧。旋转到侧视、投影点靠拢时，也要能单独选中每个轴。
function placeHandles(side: number) {
  const points = indices.map(i => {
    const part = parts.get(props.focus! + i)!
    return project(part.getWorldPosition(new Vector3()))
  })
  const arm = points[3].clone().sub(points[0]).normalize()
  const offset = new Vector2(arm.y, -arm.x).multiplyScalar(side * 48)
  const placed: Vector2[] = []
  handles.value = points.map(p => {
    const label = p.clone().add(offset)
    label.x = MathUtils.clamp(label.x, 15, width - 15)
    label.y = MathUtils.clamp(label.y, 15, height - 15)
    for (const prev of placed) {
      if (prev.distanceTo(label) < 28) label.y = prev.y + (prev.y < height - 42 ? 28 : -28)
    }
    placed.push(label)
    const line = p.clone().sub(label)
    return { x: label.x, y: label.y, length: line.length(), angle: line.angle() }
  })
}

const displayed = new Map<string, number>()
let lastDraw = 0

function draw() {
  if (!renderer || !width || !height || frame) return
  frame = requestAnimationFrame(now => {
    frame = 0
    if (!renderer || !width || !height) return
    const side = armSide()
    const aspect = width / height
    // 外壳试摆时保留整张脸和两肩，举手后仍能看清手腕。
    let span = Math.max(shell.value ? 1.59 : 1.49, 0.91 / aspect)
    if (side) {
      span = shell.value ? Math.max(1.03, 0.89 / aspect) : Math.max(0.58, 0.6 / aspect)
    } else if (props.focus === 'waist') {
      span = Math.max(1.56, 0.94 / aspect)
    } else if (props.focus) {
      span = shell.value ? Math.max(0.64, 0.67 / aspect) : Math.max(0.4, 0.38 / aspect)
    }
    camera.top = span / 2
    camera.bottom = -camera.top
    camera.right = camera.top * aspect
    camera.left = -camera.right
    camera.position.setFromSphericalCoords(3, Math.PI / 2 - elevation, azimuth).add(center)
    camera.lookAt(center)
    camera.updateProjectionMatrix()

    // 只平滑反馈；手动试摆、拖拽和首次显示必须精确落在目标角。
    const blend = props.direct || (props.focus && !props.disabled) ? 1 : 1 - Math.exp(-Math.min(32, now - lastDraw) / 36)
    lastDraw = now
    let moving = false
    for (const [name, axis] of axes) {
      const part = parts.get(name)!
      const target = props.pose[name]
      if (target == null) continue
      const current = displayed.get(name) ?? target
      let angle = current + (target - current) * blend
      if (Math.abs(target - angle) < 0.0005) angle = target
      else moving = true
      displayed.set(name, angle)
      part.quaternion.setFromAxisAngle(axis, angle)
    }
    const selected = side ? props.focus! + props.selected : ''
    for (const [mesh, { owner, material }] of armMeshes) {
      mesh.material = owner === selected ? highlight : material
    }
    renderer.render(scene, camera)
    if (moving) draw()
    if (side && parts.size) {
      placeHandles(side)
    }
  })
}

function resize() {
  width = canvas.value!.clientWidth
  height = canvas.value!.clientHeight
  if (width && height) renderer!.setSize(width, height, false)
  draw()
}

function zoom(e: WheelEvent) {
  camera.zoom = MathUtils.clamp(camera.zoom * Math.exp(-e.deltaY / 900), 0.6, 2.5)
  draw()
}

// 取下一轴相对本轴的圆周切线，投影后就是拖动方向。腕部只有自转，用末端标记作力臂。
function tangent(index: number) {
  const key = props.focus! + index
  const joint = parts.get(key)!
  const axis = axes.get(key)!.clone().transformDirection(joint.matrixWorld)
  const origin = joint.getWorldPosition(new Vector3())
  const lever = index < 3
    ? parts.get(props.focus! + (index + 1))!.getWorldPosition(new Vector3()).sub(origin)
    : new Vector3(0, 0, 1).transformDirection(joint.matrixWorld)
  const direction = project(axis.cross(lever).normalize().add(origin)).sub(project(origin))
  return direction.length() > 1 ? direction.normalize() : new Vector2(1, 0)
}

type Gesture = (dx: number, dy: number) => void
let gesture: Gesture | undefined

// 外壳把衣袖、袖口和手指拆成子网格。拾取和高亮都属于最近一级关节。
function jointOf(node?: Object3D): string | undefined {
  for (let part = node; part; part = part.parent ?? undefined) {
    if (part.userData.axis) return part.name
  }
}

function start(e: PointerEvent, index?: number) {
  if (props.inactive || e.button !== 0 || !e.isPrimary) return
  const el = canvas.value!
  const rect = el.getBoundingClientRect()
  ray.setFromCamera(new Vector2(2 * (e.clientX - rect.left) / width - 1, 1 - 2 * (e.clientY - rect.top) / height), camera)
  const hit = jointOf(ray.intersectObjects(scene.children)[0]?.object)
  if (index == null && armSide() && hit?.startsWith(props.focus!)) index = Number(hit.at(-1))

  let update: Gesture
  if (index != null && !props.disabled && !props.lockedJoints?.[index]) {
    emit('select', index)
    const angle = props.pose[props.focus! + index] ?? 0
    const dir = tangent(index)
    update = (dx, dy) => emit('joint', index, angle + (dx * dir.x + dy * dir.y) / 110)
  } else if (props.focus === 'waist' && hit === 'waist' && !props.disabled) {
    const angle = props.pose.waist ?? 0
    update = dx => emit('turn', angle + dx / 140)
  } else if (props.focus === 'head' && !props.disabled && (hit === 'pitch' || hit === 'yaw')) {
    const { yaw, pitch } = props.pose
    update = (dx, dy) => emit('look', yaw + dx / 140, pitch + dy / 180)
  } else {
    const [a, b] = [azimuth, elevation]
    update = (dx, dy) => {
      azimuth = a - dx / 150
      elevation = MathUtils.clamp(b + dy / 150, -1.4, 1.4)
      draw()
    }
  }
  el.setPointerCapture(e.pointerId)
  gesture = (x, y) => update(x - e.clientX, y - e.clientY)
}

function move(e: PointerEvent) {
  if (canvas.value!.hasPointerCapture(e.pointerId)) gesture?.(e.clientX, e.clientY)
}

watch(() => [props.inactive, props.disabled], () => { gesture = undefined })
watch(() => props.focus, () => {
  gesture = undefined
  handles.value = []
  reset()
})
watch(() => [props.pose, props.selected], draw)
watch(() => props.eyes, eyes => {
  screens?.update(eyes)
  draw()
})

function disposeModel(root: Object3D) {
  root.traverse(node => {
    if (!(node instanceof Mesh)) return
    node.geometry.dispose()
    const material = armMeshes.get(node)?.material ?? node.material
    material.map?.dispose()
    material.dispose()
  })
}

function clearModel() {
  if (model) {
    scene.remove(model)
    disposeModel(model)
    model = undefined
  }
  screens?.dispose()
  screens = undefined
  parts.clear()
  axes.clear()
  armMeshes.clear()
  handles.value = []
}

async function loadModel() {
  loading.value = true
  error.value = ''
  gesture = undefined
  clearModel()
  reset()
  try {
    const [gltf, layers] = await Promise.all([
      new GLTFLoader().loadAsync(shell.value ? shellUrl : frameUrl), loadEyeLayers(),
    ])
    if (!renderer) {
      disposeModel(gltf.scene)
      layers.forEach(t => t.dispose())
      return
    }
    model = gltf.scene
    model.traverse(node => {
      if (node.userData.axis) {
        parts.set(node.name, node)
        const axis = new Vector3().fromArray(node.userData.axis).normalize()
        // 实车右肘正角向上弯，两个模型的右肘局部轴都与它相反。拾取和绘制共用此轴。
        if (node.name === 'right_arm2') axis.negate()
        axes.set(node.name, axis)
      }
      if (!(node instanceof Mesh)) return
      if (!shell.value) {
        node.material.side = DoubleSide
        node.material.metalness = 0.12
        node.material.roughness = 0.62
      }
      const owner = jointOf(node)
      if (owner?.includes('_arm')) armMeshes.set(node, { owner, material: node.material })
    })
    screens = mountEyes(model, layers, shell.value)
    screens.update(props.eyes)
    scene.add(model)
    draw()
  } catch (err) {
    clearModel()
    error.value = '无法显示 3D 模型'
    console.error(error.value, err)
  } finally {
    loading.value = false
  }
}

onMounted(() => {
  try {
    renderer = new WebGLRenderer({ canvas: canvas.value, antialias: true, alpha: true })
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 1.5))
    const key = new DirectionalLight(0xfff5ec, 1.31)
    key.position.set(-3, 5, 4)
    const rim = new DirectionalLight(0x96dfff, 1.62)
    rim.position.set(3, 1, -3)
    scene.add(new HemisphereLight(0xf1f6ff, 0xebe7f4, 2.14), key, rim)
    observer = new ResizeObserver(resize)
    observer.observe(canvas.value!)
    void loadModel()
  } catch (err) {
    error.value = '无法启动 3D 预览'
    console.error(error.value, err)
  }
})

onUnmounted(() => {
  observer?.disconnect()
  cancelAnimationFrame(frame)
  clearModel()
  highlight.dispose()
  renderer?.dispose()
  renderer = undefined
})
</script>

<template>
  <div class="viewport" :class="{ inactive }" :inert="inactive">
    <canvas ref="canvas" aria-label="机器人姿态" title="拖动空白处旋转视角，滚轮缩放"
      @pointerdown.prevent="start($event)" @pointermove="move"
      @lostpointercapture="gesture = undefined" @wheel.prevent="zoom" />
    <button v-for="(h, i) in handles" :key="i" type="button" class="handle"
      :style="{ left: h.x + 'px', top: h.y + 'px', '--line': h.length + 'px', '--angle': h.angle + 'rad' }"
      :class="{ selected: selected === i }"
      :aria-label="'调整关节 ' + (i + 1)" :disabled="inactive || disabled || lockedJoints?.[i]"
      @pointerdown.prevent="start($event, i)" @click="emit('select', i)">
      {{ i + 1 }}
    </button>
    <button v-if="showFrameSwitch" class="reset switch" type="button" :disabled="loading || !renderer"
      :title="shell ? '切换到装配机架' : '切换到冰蓝外壳'" @click="shell = !shell; loadModel()">
      {{ shell ? '看机架' : '看外壳' }}
    </button>
    <button v-if="!error" class="reset" title="恢复视角" aria-label="恢复视角" @click="reset">
      <RotateCcw :size="15" />
    </button>
    <span v-else class="error">{{ error }}</span>
  </div>
</template>

<style scoped>
.viewport {
  flex: 1;
  min-height: 0;
  position: relative;
  overflow: hidden;
  background: radial-gradient(ellipse, #174b795c, transparent 73%);
}
canvas { position: absolute; width: 100%; height: 100%; cursor: grab; touch-action: none; }
canvas:active { cursor: grabbing; }
.inactive canvas { filter: grayscale(1); opacity: 0.38; }
.inactive button { display: none; }
.reset, .handle {
  display: grid;
  place-items: center;
  position: absolute;
  border: 1px solid var(--border-glow);
  color: var(--cyan-bright);
  background: #072449;
  cursor: pointer;
}
.reset { top: 4px; right: 4px; padding: 5px; border-radius: 4px; }
.switch { left: 4px; right: auto; height: 27px; font-size: 12px; padding: 0 8px; }
.reset:hover { border-color: var(--cyan); }
.handle {
  transform: translate(-50%, -50%);
  border-radius: 50%;
  border-color: currentColor;
  width: 26px;
  height: 26px;
  padding: 0;
  font: bold 14px Consolas, monospace;
  cursor: grab;
  touch-action: none;
}
.handle::before {
  content: "";
  position: absolute;
  left: 50%;
  transform-origin: left;
  transform: rotate(var(--angle)) translateX(13px);
  width: max(0px, calc(var(--line) - 13px));
  height: 1px;
  background: currentColor;
  pointer-events: none;
}
.handle.selected, .handle:hover { color: #ffc369; background: #49301b; }
.handle:disabled { filter: grayscale(1); opacity: .6; cursor: default; }
.error { display: grid; place-items: center; height: 100%; color: var(--warn); }
</style>
