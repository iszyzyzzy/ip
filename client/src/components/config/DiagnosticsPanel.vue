<script setup lang="ts">
import { computed } from 'vue'
import { mediaLabels, operatorLabel, talkLabel } from '@/lib/display'
import { describeNetwork } from '@/lib/network'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()

const summary = computed(() => {
  const s = wan.state.value
  const snap = wan.snapshot.value
  const stats = wan.rtcStats.value
  const net = s?.network
  const signal = describeNetwork(net)
  const board = s?.devices?.h7
  const path = stats.candidateType === 'direct' ? '直连' : stats.candidateType === 'relay' ? '中继' : ''
  return [
    {
      title: '运行与控制',
      rows: [
        ['运行模式', s ? (s.simulated ? '模拟运行' : '实机运行') : '—'],
        ['运行状态', s ? (s.stopped ? '已停止' : '运行中') : '—'],
        ['急停状态', s ? (s.latched ? '已锁定' : '未锁定') : '—'],
        ['当前控制者', s ? operatorLabel(s.owner) || '无' : '—'],
        ['控制权剩余时间', s?.owner && !wan.demo.value ? s.lease_remaining_ms + ' ms' : '—'],
        ['丢弃的底盘指令', snap ? snap.dropped_drive + ' 条' : '—'],
      ],
    },
    {
      title: '网络与音视频',
      rows: [
        ['连接方式', [path, wan.dualStatus.value].filter(Boolean).join(' · ') || '—'],
        ['往返延迟', stats.rttMs == null ? '—' : stats.rttMs + ' ms'],
        ['车端网络', net ? signal.kindLabel + (net.connected ? ' · 已连接' : ' · 已断开') : '—'],
        ['信号强度', [signal.percent == null ? '' : signal.percent + '%', signal.dbmText].filter(Boolean).join(' · ') || '—'],
        ['图传 / 拾音', snap ? mediaLabels[snap.video] + ' / ' + mediaLabels[snap.mic] : '—'],
        ['喊话状态', snap?.talk ? talkLabel(snap.talk) : '—'],
        ['视频编码 / 帧率', stats.videoCodec ? stats.videoCodec + ' / ' + (stats.videoFps ?? 0) + ' FPS' : '—'],
        ['接收码率', stats.bitrateKbps == null ? '—' : stats.bitrateKbps + ' kbps'],
        ['视频接收缓冲', stats.videoBufferMs == null ? '—' : stats.videoBufferMs + ' ms'],
        ['接收后显示耗时', wan.videoDisplayMs.value == null ? '—' : wan.videoDisplayMs.value + ' ms'],
      ],
    },
    {
      title: '设备版本',
      rows: [
        ['控制板固件', board?.firmware ? [board.firmware, board.board].filter(Boolean).join(' · ') : '—'],
        ['配置版本 / 已应用版本', s ? s.config_revision + ' / ' + s.applied_config_revision : '—'],
      ],
    },
  ]
})

const operations: Record<string, string> = {
  begin_control: '取得控制', targets: '调整姿态', teach: '调整示教状态', configure_eyes: '更新眼屏设置',
  stop: '停止运动', stop_chassis: '停止底盘', zero_neck: '设置头部零点', chassis: '调整底盘',
}
const events = computed(() => (wan.state.value?.devices?.events ?? []).slice(-12).reverse())
</script>

<template>
  <div class="diag-root dv-scroll">
    <section v-for="group in summary" :key="group.title" class="dv-card diag-card">
      <div class="dv-section-title">{{ group.title }}</div>
      <div class="kv-grid">
        <div v-for="[k, v] in group.rows" :key="k" class="kv-item">
          <span class="k">{{ k }}</span>
          <span class="v">{{ v }}</span>
        </div>
      </div>
    </section>

    <section v-if="events.length" class="dv-card diag-card">
      <div class="dv-section-title">最近控制事件</div>
      <ul class="evt-list">
        <li v-for="(e, idx) in events" :key="idx">{{ operations[e.operation] || '控制指令' }}</li>
      </ul>
    </section>
  </div>
</template>

<style scoped>
.diag-root {
  display: flex;
  flex-direction: column;
  gap: 12px;
  height: 100%;
  padding-right: 4px;
  font-size: 14px;
}
.diag-card { padding: 12px; }
.kv-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  column-gap: 28px;
}
.kv-item {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  padding: 8px;
}
.kv-item:nth-child(4n + 1),
.kv-item:nth-child(4n + 2) { background: rgba(4, 16, 40, 0.45); }
.k { color: var(--text-dim); white-space: nowrap; }
.v { text-align: right; overflow-wrap: anywhere; }
.evt-list { margin: 0; padding-left: 22px; line-height: 1.8; }
</style>
