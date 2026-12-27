<script setup lang="ts">
import { ref } from 'vue'
import {
  Activity,
  AudioLines,
  Navigation,
  MessagesSquare,
  ArrowLeft,
  Camera,
  Eye,
  GitBranch,
  Hand,
  OctagonX,
  PlugZap,
  Power,
  Sliders,
  Unlock,
} from 'lucide-vue-next'
import AiSettings from '@/components/config/AiSettings.vue'
import ControlAlert from '@/components/ControlAlert.vue'
import ConnectionConfig from '@/components/config/ConnectionConfig.vue'
import OnboardSettings from '@/components/config/OnboardSettings.vue'
import NavigationPanel from '@/components/config/NavigationPanel.vue'
import AudioManager from '@/components/config/AudioManager.vue'
import DiagnosticsPanel from '@/components/config/DiagnosticsPanel.vue'
import HeadEyesPanel from '@/components/config/HeadEyesPanel.vue'
import PresetManager from '@/components/config/PresetManager.vue'
import SequenceEditor from '@/components/config/SequenceEditor.vue'
import ServoDebugPanel from '@/components/config/ServoDebugPanel.vue'
import { demoEnabled, useWanClient } from '@/lib/wan-client'
import type { ConfigShortcut } from '@/lib/types'

const emit = defineEmits<{ back: [] }>()
const wan = useWanClient()
const hasDemo = !!demoEnabled

type SectionId = ConfigShortcut | 'audio' | 'ai' | 'connection' | 'servo' | 'diagnostics'
const section = ref<SectionId>(wan.demo.value || wan.state.value?.teaching_mask ? 'presets' : wan.mapping.value || wan.snapshot.value?.nav?.active ? 'navigation' : 'connection')

defineExpose({ openSection(id: ConfigShortcut) { section.value = id } })

const navItems: { id: SectionId, label: string, icon: any }[] = [
  { id: 'connection', label: '连接与系统设置', icon: PlugZap },
  { id: 'navigation', label: '建图与导航', icon: Navigation },
  { id: 'audio', label: '音频管理', icon: AudioLines },
  { id: 'ai', label: 'AI 语音设置', icon: MessagesSquare },
  { id: 'presets', label: '动作预设与示教', icon: Camera },
  { id: 'sequences', label: '动作序列与插值曲线', icon: GitBranch },
  { id: 'servo', label: '舵机控制与标定', icon: Sliders },
  { id: 'head', label: '头部与眼屏设置', icon: Eye },
  { id: 'diagnostics', label: '系统诊断', icon: Activity },
]
</script>

<template>
  <div class="console-root dv-screen-bg">
    <!-- 顶部全局安全条与返回大屏按钮 -->
    <header class="console-header">
      <button class="dv-btn" @click="emit('back')">
        <ArrowLeft :size="15" /> 返回遥操作大屏
      </button>

      <div class="header-title">
        <button v-if="wan.state.value?.teaching_mask" class="dv-btn dv-btn-warn" @click="section = 'presets'">示教中 · 恢复保持</button>
        <button v-else-if="wan.mapping.value" class="dv-btn dv-btn-warn" @click="section = 'navigation'">建图控制</button>
        <button v-else-if="wan.snapshot.value?.nav?.active" class="dv-btn dv-btn-warn" @click="section = 'navigation'">导航控制中</button>
        <span v-else-if="!wan.errorMessage.value">机器人系统配置与动作编排</span>
        <ControlAlert />
      </div>

      <div class="header-right">
        <span v-if="hasDemo && wan.demo.value" class="dv-pill warn">离线演示 · 仅本次有效</span>
        <span v-else class="dv-pill mono" :class="wan.online.value ? 'ok' : 'warn'">
          {{ wan.online.value ? '已连接' : wan.statusMessage.value }}
        </span>
        <button
          class="dv-btn dv-btn-sm"
          :class="wan.controlling.value ? 'dv-btn-warn' : 'dv-btn-ok'"
          :disabled="!wan.online.value || wan.busy.value"
          @click="wan.controlling.value ? wan.release() : wan.acquire()"
        >
          <template v-if="wan.controlling.value"><Power :size="13" /> 释放控制</template>
          <template v-else-if="wan.state.value?.latched"><Unlock :size="13" /> 解锁控制</template>
          <template v-else><Hand :size="13" /> 取得控制</template>
        </button>
        <button
          class="dv-btn dv-btn-sm dv-btn-danger"
          :class="{ 'stop-latched': wan.state.value?.latched }"
          :disabled="!wan.online.value"
          @click="wan.emergencyStop()"
        >
          <OctagonX :size="14" /> {{ wan.state.value?.latched ? '已急停' : '急停' }}
        </button>
      </div>
    </header>

    <div class="console-body">
      <aside class="console-nav">
        <dv-border-box-12 :color="['#00d8ff', '#1d6fff']">
          <nav class="nav-inner">
            <div class="dv-section-title">
              <span>系统配置</span>
            </div>
            <button
              v-for="item in navItems"
              :key="item.id"
              class="dv-btn nav-item"
              :disabled="item.id === 'servo' && !!wan.state.value?.teaching_mask"
              :class="{ active: section === item.id }"
              @click="section = item.id"
            >
              <component :is="item.icon" :size="15" />
              <span>{{ item.label }}</span>
            </button>
          </nav>
        </dv-border-box-12>
      </aside>

      <main class="console-main">
        <dv-border-box-13 :color="['#00d8ff', '#1d6fff']">
          <div class="main-inner">
            <OnboardSettings v-if="section === 'connection' && wan.demo.value" />
            <ConnectionConfig v-else-if="section === 'connection'" />
            <NavigationPanel v-else-if="section === 'navigation'" />
            <AudioManager v-else-if="section === 'audio'" />
            <AiSettings v-else-if="section === 'ai'" />
            <PresetManager v-else-if="section === 'presets'" />
            <SequenceEditor v-else-if="section === 'sequences'" />
            <ServoDebugPanel v-else-if="section === 'servo'" />
            <HeadEyesPanel v-else-if="section === 'head'" />
            <DiagnosticsPanel v-else />
          </div>
        </dv-border-box-13>
      </main>
    </div>
  </div>
</template>

<style scoped>
.nav-item:disabled { filter: grayscale(1); }
.console-root {
  display: flex;
  flex-direction: column;
  width: 100vw;
  height: 100vh;
  padding: 8px 12px 12px;
  gap: 10px;
}

.console-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  height: 46px;
  padding: 0 10px;
  border: 1px solid rgba(0, 216, 255, 0.28);
  border-radius: 4px;
  background: rgba(6, 22, 52, 0.85);
  flex-shrink: 0;
}

.header-title {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.console-header .dv-btn,
.header-right { flex-shrink: 0; }

.header-title > span {
  font-size: 16px;
  font-weight: 700;
  color: var(--cyan-bright);
  letter-spacing: 0.08em;
}

.header-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

.console-body {
  display: grid;
  grid-template-columns: 214px minmax(0, 1fr);
  gap: 10px;
  flex: 1;
  min-height: 0;
}

.console-nav,
.console-main {
  min-height: 0;
}

.nav-inner {
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100%;
  padding: 14px 12px;
}

.nav-item {
  width: 100%;
  justify-content: flex-start;
  padding: 10px 12px;
  font-size: 14px;
}

.main-inner {
  height: 100%;
  padding: 16px 14px 14px;
  min-height: 0;
}
</style>
