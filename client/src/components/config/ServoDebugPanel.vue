<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { Sliders } from 'lucide-vue-next'
import { useWanClient } from '@/lib/wan-client'
import PoseView from '@/components/PoseView.vue'
import { previewJoints, pwmLimits, toPwm, toRadians, type ArmSide, type Joint } from '@/lib/joints'
import { usePoseFeedback } from '@/lib/pose'

const props = defineProps<{ arm?: ArmSide }>()
const wan = useWanClient()
const selectedSide = ref<ArmSide>('left_arm')
const side = computed(() => props.arm ?? selectedSide.value)
const { pose, devices, pending } = usePoseFeedback()
const teaching = computed(() => !!wan.state.value?.teaching_mask)
watch(teaching, () => { drafts.value = {}; calOpen.value = null })
const drafts = ref<Record<string, number>>({})
const selected = ref(0)
const labels = ['肩部侧抬', '肩部前后', '肘部弯曲', '末端旋转']
const sending = ref(false)
const msg = ref('')

// 关节限位标定弹窗状态
const calOpen = ref<number | null>(null)
const calDraft = reactive({ low: 1000, zero: 1500, high: 2000 })
const calRevision = ref('')
const calSaving = ref(false)

const arms = computed(() => wan.online.value ? wan.config.value : null)
const armConfig = computed(() => arms.value?.[side.value])

function armRows(arm: ArmSide) {
  const config = arms.value?.[arm]
  const joints: Joint[] = config?.joints ?? previewJoints
  return joints.map((joint, index) => {
    const key = arm + index
    const feedback = devices.value?.[arm]?.[index]
    const fresh = !feedback?.error && Number.isFinite(feedback?.pwm)
    const ready = !!config?.enabled && fresh
    const canMove = !teaching.value && ready && wan.controlling.value && !wan.state.value?.action && !sending.value
    const pwm = drafts.value[key] ?? (fresh ? feedback.pwm : joint.center_pwm)
    // 标定时需要在旧限位之外寻找端点，其余调姿只用已标定的行程。
    const limits = side.value === arm && calOpen.value === index ? { low: 500, high: 2500 } : pwmLimits(joint)
    const valid = Number.isInteger(pwm) && pwm >= limits.low && pwm <= limits.high
    const angle = toRadians(joint, valid ? pwm : fresh ? feedback.pwm : joint.center_pwm)
    return { index, key, joint, feedback, fresh, ready, canMove, pwm, valid, angle, ...limits }
  })
}

const rows = computed(() => armRows(side.value))
const waiting = computed(() => pending.value || (!armConfig.value?.enabled ? '本臂未启用'
  : !rows.value.some(row => row.ready) ? '等待手臂反馈…' : ''))
const demoTeach = computed(() => wan.demo.value && wan.controlling.value &&
  !!((wan.state.value?.teaching_mask ?? 0) & (side.value === 'left_arm' ? 1 : 2)))
const target = computed(() => {
  const angles = { ...pose.value }
  const other = side.value === 'left_arm' ? 'right_arm' : 'left_arm'
  for (const row of [...rows.value, ...armRows(other)]) {
    if (drafts.value[row.key] != null) angles[row.key] = row.angle
  }
  return angles
})

watch(side, () => {
  selected.value = 0
  calOpen.value = null
  msg.value = ''
})
watch([pending, wan.configRevision], () => { drafts.value = {}; calOpen.value = null })

function resetDrafts() {
  for (const row of rows.value) delete drafts.value[row.key]
}

function adjust(index: number, pwm: number) {
  const row = rows.value[index]
  selected.value = index
  drafts.value[row.key] = Math.max(row.low, Math.min(row.high, Math.round(pwm)))
}

function drag(index: number, radians: number) {
  if (!rows.value[index].ready) return
  if (demoTeach.value) wan.teachDemoJoint(side.value, index, radians)
  else if (!teaching.value) adjust(index, toPwm(rows.value[index].joint, radians))
}

async function move(index: number, value: number, restoreHold = false) {
  const row = rows.value[index]
  if (!row.canMove) return
  if (!Number.isInteger(value) || (!restoreHold && (value < row.low || value > row.high))) {
    msg.value = `舵机位置须为 ${row.low}～${row.high} 的整数`
    return
  }
  sending.value = true
  msg.value = ''
  try {
    await wan.setTargets({
      servo: {
        right_arm: side.value === 'right_arm',
        joint_index: index,
        position_pwm: value,
        restore_hold: restoreHold,
      },
    })
    if (restoreHold) delete drafts.value[row.key]
  } catch (err) {
    msg.value = String((err as Error).message || err)
  } finally {
    sending.value = false
  }
}

function nudge(index: number, delta: number) {
  const row = rows.value[index]
  adjust(index, row.pwm + delta)
  move(index, drafts.value[row.key])
}

function openCalibration(index: number) {
  const j = armConfig.value?.joints?.[index]
  if (!j) return
  Object.assign(calDraft, pwmLimits(j), { zero: j.center_pwm })
  calRevision.value = wan.configRevision.value
  calOpen.value = index
}

const calError = computed(() => {
  if (calOpen.value == null) return ''
  if (wan.configRevision.value !== calRevision.value) return '车端配置已变化，请关闭后重新打开标定'
  const j = armConfig.value?.joints?.[calOpen.value]
  const { low, zero, high } = calDraft
  if (![low, zero, high].every(v => Number.isInteger(v) && v >= 500 && v <= 2500)) return '读数须为 500～2500 的整数'
  if (low >= high || zero < low || zero > high) return '最小读数应小于最大读数，且零位须落在区间内'
  if (j && Math.max(high - zero, zero - low) > Math.PI * j.pwm_per_rad) return '可动范围单侧超过 180°'
  return ''
})

async function saveCalibration() {
  if (calOpen.value == null || !rows.value[calOpen.value]?.canMove || calError.value || calSaving.value || !wan.config.value) return
  calSaving.value = true
  msg.value = ''
  try {
    const cfg = JSON.parse(JSON.stringify(wan.config.value))
    const j = cfg[side.value].joints[calOpen.value]
    j.center_pwm = calDraft.zero
    const ends = [calDraft.low, calDraft.high].map(p => toRadians(j, p))
    Object.assign(j, {
      min_rad: Math.min(...ends),
      max_rad: Math.max(...ends),
    })
    await wan.rpc('update_config', { expected_revision: calRevision.value, config: cfg })
    await wan.loadConfig()
    calOpen.value = null
    msg.value = '关节限位与零点标定已保存'
  } catch (err) {
    msg.value = String((err as Error).message || err)
  } finally {
    calSaving.value = false
  }
}
</script>

<template>
  <div class="servo-root dv-scroll">
    <div v-if="!teaching" class="top-switch">
      <div v-if="!arm" class="side-tabs">
        <button class="dv-btn" :class="{ active: side === 'left_arm' }" @click="selectedSide = 'left_arm'">左臂</button>
        <button class="dv-btn" :class="{ active: side === 'right_arm' }" @click="selectedSide = 'right_arm'">右臂</button>
      </div>
      <span v-if="waiting" class="hint">{{ waiting }}</span>
      <span v-else-if="!wan.controlling.value" class="hint">仅预览</span>
      <button class="dv-btn dv-btn-sm" :disabled="!!waiting" @click="resetDrafts">跟随当前姿态</button>
    </div>
    <div v-if="teaching && !arm" class="msg-banner">手动示教中 · 请托住手臂，在动作预设与示教页采集或恢复保持。</div>
    <div v-if="msg" class="msg-banner">{{ msg }}</div>
    <div class="editor" :class="{ teaching }">
      <section class="preview dv-card">
        <div class="dv-section-title">
          <span>{{ teaching ? (side === 'left_arm' ? '左臂' : '右臂') + (demoTeach ? '模拟' : '实测') : '目标姿态' }}</span>
          <span v-if="rows[selected].ready" class="angle mono">J{{ selected + 1 }} · {{ (rows[selected].angle * 180 / Math.PI).toFixed(1) }}°</span>
        </div>
        <PoseView :pose="teaching ? pose : target" :inactive="!!waiting" :disabled="teaching && !demoTeach"
          :locked-joints="rows.map(row => !row.ready)" :eyes="devices?.eyes" :focus="side" :selected="selected" @select="selected = $event" @joint="drag" />
        <div v-if="demoTeach" class="hint">拖动手臂或关节编号调整姿态，然后采集位置。</div>
        <div v-else-if="!teaching && !waiting" class="hint">{{ wan.controlling.value ? '松开滑块即移动。拖动模型仅作预览，点击「移动」执行。' : '拖动手臂或关节编号预览姿态，拖动空白处旋转视角。' }}</div>
      </section>
      <div class="joints-grid">
        <div v-for="row in rows" :key="row.key" class="dv-card joint-card"
          :class="{ selected: selected === row.index && row.ready, unavailable: !row.ready }"
          @pointerdown="selected = row.index" @focusin="selected = row.index">
          <div class="joint-heading">
            <strong>J{{ row.index + 1 }} · {{ labels[row.index] }}</strong>
            <span v-if="armConfig" class="hint">ID {{ row.joint.id }}</span>
            <span v-if="row.ready" class="mono angle">{{ (row.angle * 180 / Math.PI).toFixed(1) }}°</span>
            <span v-if="armConfig" class="feedback" :class="{ 'ok-txt': row.fresh }">
              {{ row.fresh ? (wan.demo.value ? '模拟 ' : '实测 ') + row.feedback.pwm : (row.feedback?.error || '无反馈') }}
            </span>
          </div>
          <input v-if="!teaching" type="range" :min="row.low" :max="row.high" step="1" class="pwm-slider"
            :aria-label="labels[row.index]" :value="row.pwm" :disabled="!row.ready || sending"
            @input="adjust(row.index, ($event.target as HTMLInputElement).valueAsNumber)"
            @change="move(row.index, ($event.target as HTMLInputElement).valueAsNumber)" />
          <fieldset v-if="!teaching" class="ctrl-row" :disabled="!row.ready">
            <button class="dv-btn dv-btn-sm" :disabled="sending || !row.valid" @click="nudge(row.index, -10)">-10</button>
            <input type="number" :min="row.low" :max="row.high" class="dv-input mono pwm-num"
              :aria-label="labels[row.index] + ' PWM'" :value="row.ready && Number.isFinite(row.pwm) ? row.pwm : ''"
              @input="drafts[row.key] = ($event.target as HTMLInputElement).valueAsNumber" />
            <button class="dv-btn dv-btn-sm" :disabled="sending || !row.valid" @click="nudge(row.index, 10)">+10</button>
            <button class="dv-btn dv-btn-sm dv-btn-ok" :disabled="!row.canMove || !row.valid" @click="move(row.index, row.pwm)">移动</button>
            <button v-if="armConfig" class="dv-btn dv-btn-sm" :disabled="!row.canMove"
              @click="move(row.index, row.feedback.pwm, true)">恢复保持</button>
            <button v-if="!arm && armConfig?.enabled" class="dv-btn dv-btn-sm"
              @click="calOpen === row.index ? (calOpen = null) : openCalibration(row.index)">
              <Sliders :size="12" /> 标定范围
            </button>
          </fieldset>

          <div v-if="row.ready && calOpen === row.index" class="cal-box">
            <div class="cal-row" v-for="f in [
              { k: 'low', label: '最小读数' },
              { k: 'zero', label: '零位读数' },
              { k: 'high', label: '最大读数' },
            ] as const" :key="f.k">
              <span class="cal-label">{{ f.label }}</span>
              <input v-model.number="calDraft[f.k]" type="number" min="500" max="2500" class="dv-input mono" />
              <button
                class="dv-btn dv-btn-sm"
                :disabled="!row.fresh"
                @click="row.fresh && (calDraft[f.k] = row.feedback.pwm)"
              >
                取实际值
              </button>
            </div>
            <div v-if="calError" class="cal-err">{{ calError }}</div>
            <div class="cal-actions">
              <button v-if="!arm" class="dv-btn dv-btn-sm" @click="calOpen = null">取消</button>
              <button
                class="dv-btn dv-btn-sm dv-btn-ok"
                :disabled="!!calError || !wan.controlling.value || calSaving"
                @click="saveCalibration"
              >
                保存标定
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.servo-root {
  display: flex;
  flex-direction: column;
  gap: 10px;
  height: 100%;
  padding-right: 4px;
  container-type: inline-size;
}
.top-switch, .side-tabs, .ctrl-row, .joint-heading { display: flex; align-items: center; gap: 8px; }
.top-switch { gap: 14px; }
.top-switch > button { margin-left: auto; }
.teaching .preview { min-height: 284px; }
.hint, .feedback { color: var(--text-dim); font-size: 13px; }
.editor {
  display: grid;
  grid-template-columns: minmax(310px, 1fr) minmax(452px, 0.95fr);
  gap: 12px;
  flex: 1;
}
.preview {
  display: flex;
  flex-direction: column;
  padding: 12px;
  min-height: 380px;
  max-height: max(420px, 100vh - 165px);
  position: sticky;
  top: 0;
  background: radial-gradient(ellipse, #12457477, #031127ba),
    linear-gradient(#00d8ff0a 1px, transparent 1px) 0 0 / 28px 28px,
    linear-gradient(90deg, #00d8ff0a 1px, transparent 1px) 0 0 / 28px 28px;
}
.preview .hint { text-align: center; padding: 8px 0 0; }
.joints-grid { display: grid; gap: 8px; }
.joint-card {
  display: flex;
  flex-direction: column;
  justify-content: center;
  padding: 10px 12px;
  gap: 8px;
}
.joint-card.selected { border-color: #ffc369a8; }
.joint-heading { font-size: 13px; }
.feedback { margin-left: auto; }
.angle { color: var(--cyan-bright); font-size: 15px; }
.selected .angle, .preview .angle { color: #ffc369; }
.ok-txt { color: #7effcf; }
.pwm-slider { width: 100%; margin: 0; accent-color: var(--cyan); cursor: pointer; }
.ctrl-row { border: 0; min-width: 0; padding: 0; margin: 0; gap: 6px; }
.unavailable { filter: grayscale(1); opacity: .58; }
.pwm-slider:disabled { cursor: default; }
.pwm-num:invalid { border-color: var(--warn); }
.pwm-num { flex: 1; min-width: 62px; text-align: center; padding: 4px; }
@container (max-width: 795px) {
  .editor { grid-template-columns: minmax(252px, 1fr) minmax(298px, 1fr); }
  .ctrl-row { flex-wrap: wrap; }
  .preview .hint { line-height: 1.6; }
}

.cal-box {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 8px;
  border-top: 1px dashed rgba(0, 216, 255, 0.3);
}

.cal-row {
  display: grid;
  grid-template-columns: 70px 1fr 78px;
  gap: 6px;
  align-items: center;
}

.cal-label {
  font-size: 12px;
  color: var(--text-dim);
}

.cal-err {
  font-size: 12px;
  color: #ff8e9b;
}

.cal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}

.msg-banner {
  padding: 6px 10px;
  border: 1px solid rgba(0, 216, 255, 0.45);
  background: rgba(8, 42, 92, 0.7);
  border-radius: 3px;
  font-size: 12px;
  color: var(--cyan-bright);
}

</style>
