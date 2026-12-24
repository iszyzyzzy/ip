const limit = 32 * 1024 * 1024
const rate = 48000

export function pcmWave(audio: AudioBuffer): Blob {
  const channels = audio.numberOfChannels
  const bytes = audio.length * channels * 2
  if (channels > 2) throw new Error('请选择单声道或双声道音频')
  if (bytes + 44 > limit) throw new Error('转换为 WAV 后超过 32 MiB，请先剪短音频')
  const buffer = new ArrayBuffer(44 + bytes)
  const view = new DataView(buffer)
  function tag(offset: number, text: string) {
    new Uint8Array(buffer, offset, text.length).set(new TextEncoder().encode(text))
  }
  tag(0, 'RIFF')
  view.setUint32(4, 36 + bytes, true)
  tag(8, 'WAVEfmt ')
  view.setUint32(16, 16, true)
  view.setUint16(20, 1, true)
  view.setUint16(22, channels, true)
  view.setUint32(24, audio.sampleRate, true)
  view.setUint32(28, audio.sampleRate * channels * 2, true)
  view.setUint16(32, channels * 2, true)
  view.setUint16(34, 16, true)
  tag(36, 'data')
  view.setUint32(40, bytes, true)
  for (let ch = 0; ch < channels; ch++) {
    const samples = audio.getChannelData(ch)
    for (let i = 0; i < samples.length; i++) {
      const v = Math.max(-32768, Math.min(32767, Math.round(samples[i] * 32768)))
      view.setInt16(44 + 2 * (i * channels + ch), v, true)
    }
  }
  return new Blob([buffer], { type: 'audio/wav' })
}

export async function prepareAudio(file: File): Promise<Blob> {
  if (!file.size || file.size > limit) throw new Error('请选择不超过 32 MiB 的非空音频')
  // 标准 PCM16 原样上传，避免重采样放大低采样率语音文件。
  const h = new DataView(await file.slice(0, 36).arrayBuffer())
  if (h.byteLength === 36 && h.getUint32(0) === 0x52494646 && h.getUint32(8) === 0x57415645 &&
      h.getUint32(12) === 0x666d7420 && h.getUint16(20, true) === 1 && h.getUint16(34, true) === 16 &&
      [1, 2].includes(h.getUint16(22, true)) &&
      [8000,16000,22050,24000,32000,44100,48000,88200,96000,192000].includes(h.getUint32(24, true))) return file
  const decoder = new OfflineAudioContext(2, 1, rate)
  const audio = await decoder.decodeAudioData(await file.arrayBuffer()).catch(() => {
    throw new Error('无法解码此音频，请检查文件或选择 MP3、FLAC、WAV 等格式')
  })
  return pcmWave(audio)
}
