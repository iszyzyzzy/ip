<script setup lang="ts">
import { computed, ref, watchEffect } from 'vue'
import { Maximize2, Minimize2, RefreshCw } from 'lucide-vue-next'
import { talkLabel } from '@/lib/display'
import { clientConfig } from '@/lib/settings'
import { useWanClient } from '@/lib/wan-client'

const wan = useWanClient()

const videoEl = ref<HTMLVideoElement | null>(null)
const audioEl = ref<HTMLAudioElement | null>(null)
const coverMode = ref(false)

watchEffect(cleanup => {
  const el = videoEl.value
  if (!el) return
  const stream = wan.remoteVideoStream.value
  el.srcObject = stream
  if (!stream || !el.requestVideoFrameCallback) return
  // receiveTime 是最后一个分包的接收时刻，不能把这段耗时当作相机到屏幕的总延迟。
  let sum = 0, count = 0, start = performance.now()
  const measure: VideoFrameRequestCallback = (now, frame) => {
    wan.noteVideoFrame(stream)
    if (frame.receiveTime != null && frame.expectedDisplayTime >= frame.receiveTime) {
      sum += frame.expectedDisplayTime - frame.receiveTime
      count++
    }
    if (now - start >= 1000) {
      wan.videoDisplayMs.value = count ? Math.round(sum / count) : null
      sum = count = 0
      start = now
    }
    handle = el.requestVideoFrameCallback(measure)
  }
  let handle = el.requestVideoFrameCallback(measure)
  cleanup(() => {
    el.cancelVideoFrameCallback(handle)
    wan.videoDisplayMs.value = null
  })
})

watchEffect(() => {
  const el = audioEl.value
  if (!el) return
  el.srcObject = wan.remoteAudioStream.value
  el.muted = !clientConfig.mic_listen_enabled
  // 开启自动半双工时，按住讲话自动压低车端回传监听音量以防回声。
  el.volume = clientConfig.auto_half_duplex && wan.talking.value ? 0.12 : 1.0
})

const hasVideo = computed(() => !!wan.remoteVideoStream.value)

const videoWarning = computed(() => {
  if (!wan.online.value) return ''
  if (wan.snapshot.value?.video === 'offline') return '车端图传离线'
  if (!wan.capabilities.value.video || wan.snapshot.value?.video === 'inactive') return '车端未启用图传'
  return ''
})

const videoStatus = computed(() => {
  if (wan.online.value) return videoWarning.value || '正在等待图传信号…'
  return wan.busy.value || wan.reconnecting.value ? wan.statusMessage.value : '连接车辆后查看实时画面'
})

const resolutionText = computed(() => {
  const s = wan.rtcStats.value
  if (!s.videoWidth || !s.videoHeight) return '—'
  return `${s.videoWidth}×${s.videoHeight}`
})

const talk = computed(() => wan.snapshot.value?.talk)
</script>

<template>
  <div class="video-stage">
    <dv-border-box-11 title="实时图传监控" :title-width="220" :color="['#00d8ff', '#1d6fff']">
      <div class="stage-inner">
        <video
          v-show="hasVideo"
          ref="videoEl"
          autoplay
          playsinline
          muted
          class="video-feed"
          :class="{ cover: coverMode }"
        />
        <audio ref="audioEl" autoplay playsinline />

        <div v-if="!hasVideo" class="empty-stage">
          {{ videoStatus }}
        </div>

        <div v-if="hasVideo" class="hud-top-left mono">
          <span v-if="videoWarning" class="dv-pill warn">{{ videoWarning }}</span>
          <span v-else class="dv-pill">
            {{ resolutionText }} · {{ wan.rtcStats.value.videoFps ?? 0 }} FPS
            <template v-if="wan.rtcStats.value.videoCodec"> · {{ wan.rtcStats.value.videoCodec }}</template>
          </span>
          <span v-if="!videoWarning && wan.videoDisplayMs.value != null && !wan.videoFrozen.value" class="dv-pill"
            title="最近一秒，视频帧收齐到预计显示的平均耗时，不含采集与网络传输">
            接收后显示耗时 {{ wan.videoDisplayMs.value }} ms
          </span>
        </div>

        <!-- 右上角控制按钮 -->
        <div class="hud-top-right">
          <button
            class="dv-btn dv-btn-sm"
            v-if="hasVideo"
            :title="coverMode ? '显示完整画面' : '裁剪并铺满画面'"
            @click="coverMode = !coverMode"
          >
            <component :is="coverMode ? Minimize2 : Maximize2" :size="14" />
          </button>
          <button
            v-if="wan.online.value"
            class="dv-btn dv-btn-sm"
            :disabled="wan.busy.value"
            title="重新连接车辆"
            @click="wan.connect()"
          >
            <RefreshCw :size="14" />
          </button>
        </div>

        <!-- 画面冻结警告 -->
        <div v-if="wan.videoFrozen.value" class="freeze-banner">
          图传已停顿，正在等待新帧或自动重连
        </div>

        <!-- 右下角喊话状态提示 -->
        <div v-if="wan.online.value && talk && talk.phase !== 'idle'" class="hud-bottom-right">
          <span class="dv-pill" :class="wan.talking.value ? 'ok' : talk.phase === 'failed' ? 'danger' : ''">
            {{ talkLabel(talk) }}
          </span>
        </div>
      </div>
    </dv-border-box-11>
  </div>
</template>

<style scoped>
.video-stage {
  width: 100%;
  height: 100%;
  min-height: 0;
}

.stage-inner {
  position: relative;
  width: 100%;
  height: 100%;
  padding: 46px 14px 14px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.video-feed {
  width: 100%;
  height: 100%;
  border-radius: 3px;
  border: 1px solid rgba(0, 216, 255, 0.35);
  background: #020814;
  object-fit: contain;
}

.video-feed.cover {
  object-fit: cover;
}

.empty-stage {
  color: var(--text-dim);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  border: 1px dashed rgba(0, 216, 255, 0.28);
  border-radius: 4px;
  background: radial-gradient(circle at center, rgba(10, 42, 92, 0.35), rgba(3, 10, 24, 0.92));
}

.hud-top-left {
  position: absolute;
  top: 56px;
  left: 24px;
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  right: 112px;
}

.hud-top-left .dv-pill,
.hud-bottom-right .dv-pill {
  background-color: rgba(3, 15, 32, 0.82);
}

.hud-top-right {
  position: absolute;
  top: 56px;
  right: 24px;
  display: flex;
  gap: 6px;
}

.hud-bottom-right {
  position: absolute;
  bottom: 24px;
  right: 24px;
  pointer-events: none;
}

.freeze-banner {
  position: absolute;
  bottom: 26px;
  left: 50%;
  transform: translateX(-50%);
  padding: 6px 14px;
  border: 1px solid rgba(255, 176, 32, 0.85);
  background: rgba(90, 46, 0, 0.88);
  color: #ffe29e;
  font-size: 13px;
  font-weight: 700;
  border-radius: 3px;
}
</style>
