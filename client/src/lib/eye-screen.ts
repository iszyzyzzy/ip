import { CircleGeometry, MathUtils, Mesh, type Object3D, ShaderMaterial, type Texture, TextureLoader, Vector4 } from 'three'
import art from '../../../eyes/assets/eye.json'
import fragmentShader from '@/assets/eye.frag?raw'

interface Eye {
  gazeX?: number
  gazeY?: number
  openness?: number
  brow?: number
}

export interface EyeState {
  config?: Record<string, any>
  renderedPose?: { left: Eye, right: Eye, roll?: number }
  expression?: 'NORMAL' | 'HAPPY' | 'EXCITED'
}

const files = import.meta.glob<string>('../../../eyes/assets/layers/*.png', {
  eager: true, query: '?url', import: 'default',
})
const { motion, defaults } = art
const names = ['iris', 'pupil', 'highlights', 'sclera', 'upper_lid', 'lower_lid', 'brow'] as const
const maskKeys = names.map(name => name.replace('_lid', 'Lid'))
const placement = names.map(name => {
  const layer = art.placement[name]
  return new Vector4(layer.offset[0], layer.offset[1], layer.scale, layer.gaze)
})

export async function loadEyeLayers() {
  const loader = new TextureLoader()
  return Promise.all(art.textures.map(async file => {
    const texture = await loader.loadAsync(files['../../../eyes/assets/' + file])
    texture.flipY = false
    return texture
  }))
}

function rgb(color: Record<string, number> | undefined, fallback: number[]) {
  return color ? [color.r ?? 0, color.g ?? 0, color.b ?? 0] : fallback
}

export function mountEyes(model: Object3D, layers: Texture[]) {
  const geometry = new CircleGeometry(1, 64)
  const screens = (['left', 'right'] as const).map(side => {
    const material = new ShaderMaterial({
      vertexShader: `
        varying vec2 screenUV;
        void main() {
          screenUV = vec2(uv.x, 1.0 - uv.y);
          gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
        }`,
      fragmentShader,
      uniforms: {
        layers: { value: layers }, placement: { value: placement },
        motion: { value: [...motion.gaze_range, motion.blink_pivot, motion.canvas] },
        lids: { value: [motion.upper_lid_y, motion.lower_lid_y] },
        side: { value: side === 'left' ? 1 : -1 },
        pose: { value: new Vector4() }, roll: { value: 0 }, tilt: { value: 0 },
        fit: { value: 1 }, irisScale: { value: 1 }, pupilScale: { value: 1 },
        backdrop: { value: defaults.background }, tint: { value: defaults.iris },
        enabled: { value: [] }, expression: { value: 0 },
      },
    })
    const screen = new Mesh(geometry, material)
    screen.name = 'eye_' + side
    model.getObjectByName(screen.name)!.add(screen)
    return { side, material }
  })

  function update(state?: EyeState) {
    const config = state?.config ?? {}
    const mask = config.layers
    // 定睛模式只画注视目标，忽略目标附近的随机眼跳。
    const sim = config.mode === 'SIMULATOR' ? config.simulator : undefined
    const enabled = names.map((name, i) => Number(mask?.[maskKeys[i]] ?? mask?.[name] ?? true))
    for (const { side, material } of screens) {
      const u = material.uniforms
      const eye = state?.renderedPose?.[side]
      const gazeX = sim
        ? MathUtils.clamp((sim.targetX ?? sim.target_x) - u.side.value * sim.convergence, -1, 1)
        : eye?.gazeX ?? 0
      const gazeY = sim ? sim.targetY ?? sim.target_y : eye?.gazeY ?? 0
      // protobuf 省略值为 0 的字段：空对象是闭眼，整只眼缺失才显示默认睁眼。
      const opening = eye ? eye.openness ?? 0 : 1
      u.pose.value.set(gazeX, gazeY, opening, eye?.brow ?? 0)
      u.roll.value = state?.renderedPose?.roll ?? sim?.roll ?? 0
      u.tilt.value = config.tilt ?? defaults.tilt
      u.fit.value = (config.scale ?? 1) / 0.68
      u.irisScale.value = (config.irisSize ?? config.iris_size ?? defaults.iris_size) / 0.2
      u.pupilScale.value = (config.pupil ?? defaults.pupil) / 0.4
      u.backdrop.value = rgb(config.background, defaults.background)
      u.tint.value = rgb(config.iris, defaults.iris)
      u.enabled.value = enabled
      u.expression.value = state?.expression === 'HAPPY' ? 1 : state?.expression === 'EXCITED' ? 2 : 0
    }
  }

  function dispose() {
    geometry.dispose()
    for (const { material } of screens) material.dispose()
    for (const texture of layers) texture.dispose()
  }

  return { update, dispose }
}
