<script setup lang="ts">
import { computed } from 'vue'
import { Box, PlugZap, Unplug } from 'lucide-vue-next'
import ControlAlert from '@/components/ControlAlert.vue'
import ActionButtonRail from '@/components/dashboard/ActionButtonRail.vue'
import ControlDeck from '@/components/dashboard/ControlDeck.vue'
import Telemetry from '@/components/dashboard/DemoTelemetry.vue'
import RobotModel from '@/components/dashboard/RobotModel.vue'
import SystemStatusCard from '@/components/dashboard/SystemStatusCard.vue'
import VideoStage from '@/components/dashboard/VideoStage.vue'
import { demoEnabled, useWanClient } from '@/lib/wan-client'

import type { ConfigShortcut } from '@/lib/types'

const emit = defineEmits<{ openConfig: [shortcut?: ConfigShortcut] }>()
const wan = useWanClient()
const hasDemo = !!demoEnabled

const DemoTelemetry = demoEnabled ? Telemetry : undefined
const title = computed(() => demoEnabled && wan.demo.value ? 'IP机器人 · 离线演示' : 'IP机器人远程操作客户端')
</script>

<template>
  <div class="dashboard-root dv-screen-bg">
    <!-- 传统大屏顶部标题装饰区 -->
    <header class="top-bar">
      <div class="top-left">
        <ControlAlert v-if="wan.errorMessage.value" />
        <dv-decoration-8 v-else class="deco-wing" :color="['#00d8ff', '#1d6fff']" />
      </div>

      <div class="top-center">
        <div class="main-title">{{ title }}</div>
        <dv-decoration-5 class="deco-center" :color="['#00d8ff', '#1d6fff']" :dur="4" />
      </div>

      <div class="top-right">
        <div class="top-actions">
          <button v-if="hasDemo && wan.startDemo && !wan.online.value && !wan.reconnecting.value"
            class="dv-btn dv-btn-sm" :disabled="wan.busy.value" @click="wan.startDemo()">
            <Box :size="13" /> 离线演示
          </button>
          <button
            v-if="!wan.online.value && !wan.reconnecting.value"
            class="dv-btn dv-btn-sm dv-btn-ok"
            :disabled="wan.busy.value"
            @click="wan.connect()"
          >
            <PlugZap :size="13" /> 连接
          </button>
          <button
            v-else
            class="dv-btn dv-btn-sm dv-btn-warn"
            @click="wan.disconnect()"
          >
            <Unplug :size="13" /> {{ hasDemo && wan.demo.value ? '退出演示' : wan.reconnecting.value ? '取消重连' : '断开' }}
          </button>
        </div>
        <dv-decoration-8 :reverse="true" class="deco-wing" :color="['#00d8ff', '#1d6fff']" />
      </div>
    </header>

    <main class="grid-body">
      <aside class="area-left">
        <dv-border-box-12 :color="['#00d8ff', '#1d6fff']">
          <div class="left-inner">
            <DemoTelemetry v-if="hasDemo && wan.demo.value" />
            <template v-else>
              <RobotModel class="pose" />
              <SystemStatusCard />
            </template>
          </div>
        </dv-border-box-12>
      </aside>

      <section class="area-video">
        <div v-if="hasDemo && wan.demo.value" class="stage dv-card">
          <RobotModel style="height: 100%" />
          <span v-if="wan.state.value?.latched" class="stopped">演示已急停 · 点击解锁控制继续</span>
        </div>
        <VideoStage v-else />
      </section>

      <aside class="area-actions">
        <ActionButtonRail />
      </aside>

      <section class="area-control">
        <ControlDeck @open-config="emit('openConfig', $event)" />
      </section>
    </main>
  </div>
</template>

<style scoped>
.dashboard-root {
  display: flex;
  flex-direction: column;
  width: 100vw;
  height: 100vh;
  padding: 6px 10px 10px;
  gap: 8px;
}

.top-bar {
  display: grid;
  grid-template-columns: 1fr 440px 1fr;
  align-items: center;
  height: 52px;
  flex-shrink: 0;
}

.top-left,
.top-right {
  position: relative;
  display: flex;
  align-items: center;
  height: 100%;
}

.top-right {
  justify-content: flex-end;
}

.deco-wing {
  width: min(15vw, 220px);
  height: 40px;
  opacity: 0.85;
}

.top-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-right: 8px;
}

.top-center {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  height: 100%;
}

.main-title {
  font-size: 19px;
  font-weight: 800;
  letter-spacing: 0.14em;
  color: var(--cyan-bright);
  text-shadow: 0 0 12px rgba(0, 216, 255, 0.7);
  white-space: nowrap;
}

.deco-center {
  width: 400px;
  height: 20px;
}

.grid-body {
  display: grid;
  grid-template-columns: 280px 1fr 220px;
  grid-template-rows: 1fr 158px;
  gap: 8px;
  flex: 1;
  min-height: 0;
}

.area-left {
  grid-column: 1;
  grid-row: 1;
  min-height: 0;
}

.left-inner {
  display: flex;
  flex-direction: column;
  gap: 10px;
  height: 100%;
  padding: 14px 12px;
}

.pose {
  flex: 1;
}

.stage {
  position: relative;
  height: 100%;
  padding: 14px 18px;
  background: radial-gradient(ellipse at 50% 50%, #143968, #071930 78%);
}
.stopped { position: absolute; bottom: 18px; left: 18px; color: var(--warn); }
.area-video {
  grid-column: 2;
  grid-row: 1;
  min-height: 0;
}

.area-actions {
  display: grid;
  grid-template-rows: minmax(0, 1fr);
  gap: 8px;
  grid-column: 3;
  grid-row: 1;
  min-height: 0;
}

.area-control {
  grid-column: 1 / -1;
  grid-row: 2;
  min-height: 0;
}
</style>
