<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { Camera, Play, Plus, RefreshCw, Trash2 } from 'lucide-vue-next'
import type { ActionRecord } from '@/lib/types'
import { useWanClient } from '@/lib/wan-client'

import WaistPose from './WaistPose.vue'
import { usePoseFeedback } from '@/lib/pose'
import HeadPose from './HeadPose.vue'
import ServoDebugPanel from './ServoDebugPanel.vue'

const wan = useWanClient()
const { pending } = usePoseFeedback()
const busy = ref(false)
const msg = ref('')
const editing = ref<ActionRecord | null>(null)
const name = ref('')
const moveSeconds = ref(1.0)
const expression = ref('')
const waistDeg = ref(0)
const include = ref({ left_arm: true, right_arm: true, neck: false, waist: false })

const parts = [
  { id: 'head', label: '头部' },
  { id: 'waist', label: '腰部' },
  { id: 'left_arm', label: '左臂' },
  { id: 'right_arm', label: '右臂' },
] as const
const activePart = ref<typeof parts[number]['id']>('head')
const presets = computed(() => wan.actions.value.filter(r => !r.deleted && r.action.preset))
const teaching = computed(() => wan.state.value?.teaching_mask ?? 0)
const teachArms = [
  { key: 'left_arm', bit: 1, label: '左臂' },
  { key: 'right_arm', bit: 2, label: '右臂' },
] as const

function taughtParts(mask: number) {
  return { left_arm: !!(mask & 1), right_arm: !!(mask & 2), neck: false, waist: false }
}

watch(teaching, (mask, previous) => {
  if (mask) {
    const changed = mask & ~(previous ?? 0)
    activePart.value = (changed || mask) & 1 ? 'left_arm' : 'right_arm'
    // 先调好头腰再摆手臂时，保留已勾选的头腰。
    include.value = { ...taughtParts(mask), neck: include.value.neck, waist: include.value.waist }
  }
}, { immediate: true })

async function teach(arm: typeof teachArms[number]) {
  const free = !(teaching.value & arm.bit)
  if (!wan.demo.value && !confirm(free ? '请先托住' + arm.label + '。卸力后手臂会下落，断开连接不会自动恢复。确认进入示教？'
    : '请托住' + arm.label + '，确认在当前位置恢复保持？')) return
  busy.value = true
  try {
    await wan.rpc('targets', { teaching: { right_arm: arm.bit === 2, free } })
    msg.value = wan.demo.value ? (free ? '模拟卸力中，拖动模型摆好手臂后采集。' : '已恢复模拟保持。') : free ? '托住手臂摆好并停稳，待实测值更新后采集。' : '已发送保持指令，请确认托力后再松手。'
  } catch (err) { msg.value = String(err) }
  finally { busy.value = false }
}

const runningName = computed(() => wan.state.value?.action || '')

onMounted(() => {
  if (wan.online.value) wan.loadActions()
})
watch(() => wan.online.value, on => {
  if (on) wan.loadActions()
})

function resetNew() {
  editing.value = null
  name.value = ''
  moveSeconds.value = 1.0
  expression.value = ''
  include.value = teaching.value ? taughtParts(teaching.value) : {
    left_arm: !!wan.config.value?.left_arm?.enabled,
    right_arm: !!wan.config.value?.right_arm?.enabled,
    neck: false,
    waist: false,
  }
  msg.value = ''
}

function selectPreset(record: ActionRecord) {
  editing.value = record
  name.value = record.action.name
  const p = record.action.preset
  moveSeconds.value = (p?.move_ms ?? 1000) / 1000
  expression.value = p?.targets.eye_expression ?? ''
  waistDeg.value = (p?.targets.waist?.yaw_rad ?? 0) * 180 / Math.PI
  include.value = {
    left_arm: !!p?.targets.left_arm,
    right_arm: !!p?.targets.right_arm,
    neck: !!p?.targets.neck,
    waist: !!p?.targets.waist,
  }
  msg.value = ''
}

async function save(capturePose: boolean) {
  if (busy.value) return
  const key = name.value.trim()
  if (!key) {
    msg.value = '请输入预设名称'
    return
  }
  if (capturePose && include.value.waist && !wan.state.value?.devices?.waist?.online) {
    msg.value = '车端未配置腰部，无法重新采集腰部位置'
    return
  }
  const existing = wan.actions.value.find(r => r.action.name === key)
  if (existing && !existing.deleted && !editing.value) {
    msg.value = '同名动作已存在，请从左侧列表选择编辑'
    return
  }
  const expected_revision = editing.value?.revision ?? existing?.revision ?? '0'
  const move_ms = Math.max(1, Math.min(9999, Math.round(Number(moveSeconds.value) * 1000)))
  const eye_expression = expression.value || undefined

  busy.value = true
  msg.value = ''
  try {
    let saved: ActionRecord
    if (capturePose) {
      saved = await wan.rpc('capture_preset', {
        name: key,
        expected_revision,
        move_ms,
        eye_expression,
        left_arm: include.value.left_arm && !!wan.config.value?.left_arm?.enabled,
        right_arm: include.value.right_arm && !!wan.config.value?.right_arm?.enabled,
        neck: include.value.neck && !!wan.config.value?.neck?.enabled,
        waist: include.value.waist,
      })
    } else {
      if (include.value.waist && !(Math.abs(waistDeg.value) <= 90 && Number.isFinite(waistDeg.value))) {
        throw new Error('腰部角度须在 −90° 到 90° 之间')
      }
      saved = await wan.rpc('put_action', {
        expected_revision,
        action: {
          name: key,
          preset: {
            move_ms,
            targets: {
              ...editing.value?.action.preset?.targets,
              waist: include.value.waist ? { yaw_rad: waistDeg.value * Math.PI / 180, duration_ms: move_ms } : undefined,
              eye_expression,
            },
          },
        },
      })
    }
    await wan.loadActions()
    selectPreset(saved)
    msg.value = `预设「${key}」已保存`
  } catch (err) {
    msg.value = String((err as Error).message || err)
  } finally {
    busy.value = false
  }
}

async function remove() {
  if (!editing.value || busy.value) return
  if (!confirm(`删除预设「${editing.value.action.name}」？`)) return
  busy.value = true
  try {
    await wan.rpc('delete_action', {
      name: editing.value.action.name,
      expected_revision: editing.value.revision,
    })
    await wan.loadActions()
    resetNew()
    msg.value = '预设已删除'
  } catch (err) {
    msg.value = String((err as Error).message || err)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="preset-layout">
    <div class="preset-list dv-card">
      <div class="dv-section-title">
        <span>动作预设库</span>
        <div class="row-gap">
          <button class="dv-btn dv-btn-sm" :disabled="!wan.online.value" @click="wan.loadActions()">
            <RefreshCw :size="12" />
          </button>
          <button class="dv-btn dv-btn-sm dv-btn-ok" @click="resetNew">
            <Plus :size="12" /> 新建
          </button>
        </div>
      </div>

      <div class="items dv-scroll">
        <div v-if="!presets.length" class="empty">暂无动作预设</div>
        <div
          v-for="item in presets"
          :key="item.action.name"
          class="item"
          :class="{ active: editing?.action.name === item.action.name }"
          @click="selectPreset(item)"
        >
          <div>
            <strong>{{ item.action.name }}</strong>
            <div class="sub mono">{{ ((item.action.preset?.move_ms ?? 1000) / 1000).toFixed(2) }} s</div>
          </div>
          <button
            class="dv-btn dv-btn-sm"
            :disabled="!!pending || !wan.controlling.value || !!runningName || !!teaching || !!wan.snapshot.value?.nav?.active"
            @click.stop="wan.runAction(item.action.name)"
          >
            <Play :size="12" />
          </button>
        </div>
      </div>
    </div>

    <div class="preset-form dv-card dv-scroll" :class="{ teaching }">
      <div class="dv-section-title">
        <span>{{ editing ? `编辑预设：${editing.action.name}` : '采集或新建预设姿态' }}</span>
        <button
          v-if="editing"
          class="dv-btn dv-btn-sm dv-btn-danger"
          :disabled="!wan.online.value || busy"
          @click="remove"
        >
          <Trash2 :size="12" /> 删除
        </button>
      </div>

      <div v-if="msg" class="msg-banner">{{ msg }}</div>

      <label class="field">
        预设名称
        <input v-model="name" class="dv-input" maxlength="64" :readonly="!!editing" />
      </label>

      <div v-if="wan.config.value" class="field">
        <span>包含部位</span>
        <div class="checks">
          <label v-if="wan.state.value?.devices?.waist?.online || include.waist">
            <input v-model="include.waist" type="checkbox" /> 腰部
          </label>
          <label v-if="wan.config.value?.left_arm?.enabled">
            <input v-model="include.left_arm" type="checkbox" /> 左臂
          </label>
          <label v-if="wan.config.value?.right_arm?.enabled">
            <input v-model="include.right_arm" type="checkbox" /> 右臂
          </label>
          <label v-if="wan.config.value?.neck?.enabled">
            <input v-model="include.neck" type="checkbox" /> 头部
          </label>
        </div>
      </div>
      <label v-if="editing && include.waist" class="field">
        预设腰角 (°)，采集时以实测为准
        <input v-model.number="waistDeg" type="number" min="-90" max="90" step="0.1" class="dv-input" />
      </label>

      <div class="two-col">
        <label class="field">
          默认运动时间 (s)
          <input v-model.number="moveSeconds" type="number" min="0.001" max="9.999" step="0.1" class="dv-input" />
        </label>
        <label class="field">
          关联表情
          <select v-model="expression" class="dv-select">
            <option value="">不切换表情</option>
            <option value="NORMAL">普通</option>
            <option value="HAPPY">笑眼</option>
            <option value="EXCITED">兴奋</option>
          </select>
        </label>
      </div>

      <div class="row-gap">
        <button class="dv-btn dv-btn-ok" :disabled="!!pending || busy || !name.trim()" @click="save(true)">
          <Camera :size="14" /> 采集当前位置并保存
        </button>
        <button
          v-if="editing"
          class="dv-btn"
          :disabled="!wan.online.value || busy"
          @click="save(false)"
        >
          保存时间、腰角与表情
        </button>
      </div>
      <section class="pose-controls dv-card">
        <div class="pose-toolbar">
          <div class="row-gap manual" role="group" aria-label="手动调姿">
            <strong>手动调姿</strong>
            <button v-for="part in parts" :key="part.id" class="dv-btn" :disabled="!!pending || !!teaching"
              :class="{ active: !pending && !teaching && activePart === part.id }" :aria-pressed="!teaching && activePart === part.id"
              @click="activePart = part.id">{{ part.label }}</button>
          </div>
          <div class="row-gap" role="group" aria-label="卸力示教">
            <button v-for="arm in teachArms" :key="arm.key" class="dv-btn"
              :class="teaching & arm.bit ? 'dv-btn-ok' : 'dv-btn-warn'"
              :disabled="!!pending || busy || !!runningName || !wan.controlling.value || !wan.config.value?.[arm.key]?.enabled || wan.snapshot.value?.nav?.active"
              @click="teach(arm)">
              {{ arm.label }}{{ teaching & arm.bit ? '恢复保持' : '卸力示教' }}
            </button>
          </div>
        </div>
        <div v-if="teaching === 3" class="row-gap">
          <button v-for="arm in teachArms" :key="arm.key" class="dv-btn dv-btn-sm"
            :class="{ active: activePart === arm.key }" @click="activePart = arm.key">{{ arm.label }}{{ wan.demo.value ? '模拟' : '实测' }}</button>
        </div>
        <HeadPose v-if="activePart === 'head'" />
        <WaistPose v-else-if="activePart === 'waist'" :seconds="moveSeconds" @moved="include.waist = true" />
        <ServoDebugPanel v-else :arm="activePart" class="pose-arms" />
      </section>
    </div>
  </div>
</template>

<style scoped>
.preset-layout {
  display: grid;
  grid-template-columns: clamp(180px, 18vw, 260px) minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr);
  gap: 12px;
  height: 100%;
  min-height: 0;
}

.pose-controls {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  padding: 12px;
}
.pose-arms { height: auto; overflow: visible; }
.pose-toolbar, .pose-toolbar .row-gap { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.pose-toolbar { justify-content: space-between; }
.manual strong { font-size: 13px; color: var(--text-dim); margin-right: 2px; }
.manual:has(button:disabled) { filter: grayscale(1); }
.teaching .pose-controls { padding: 8px; gap: 8px; }


.preset-list,
.preset-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 12px;
  min-height: 0;
}

.items {
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex: 1;
}

.item {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 8px 10px;
  border: 1px solid rgba(0, 216, 255, 0.22);
  border-radius: 4px;
  background: rgba(4, 18, 44, 0.72);
  cursor: pointer;
}

.item.active,
.item:hover {
  border-color: var(--cyan-bright);
  background: rgba(12, 52, 112, 0.75);
}

.sub {
  font-size: 11px;
  color: var(--text-dim);
}

.field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 12px;
  color: var(--text-dim);
}

.checks {
  display: flex;
  gap: 16px;
  color: var(--text-main);
  font-size: 13px;
}

.two-col {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 12px;
}

.row-gap {
  display: flex;
  gap: 8px;
}

.msg-banner {
  padding: 6px 10px;
  border: 1px solid rgba(0, 216, 255, 0.45);
  background: rgba(8, 42, 92, 0.7);
  border-radius: 3px;
  font-size: 12px;
  color: var(--cyan-bright);
}

.tip {
  margin: 0;
  font-size: 12px;
  color: var(--text-dim);
  line-height: 1.5;
}

.empty {
  padding: 20px;
  text-align: center;
  font-size: 12px;
  color: var(--text-dim);
}
</style>
