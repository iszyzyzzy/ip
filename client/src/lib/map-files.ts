import { useWanClient } from './wan-client'

export type XY = [number, number]
export type Wall = { id: number, points: XY[], closed: boolean, remark: string }

export function readWalls(rows: any[]): Wall[] {
  return rows.map(row => {
    const raw = typeof row.data === 'string' ? JSON.parse(row.data) : row.data
    if (!Array.isArray(raw) || raw.length < 2 || !raw.every(pt => Array.isArray(pt) &&
        pt.length === 2 && pt.every(Number.isFinite))) throw new Error('虚拟墙坐标格式错误')
    const points: XY[] = raw.map(([x, y]) => [x, y])
    const closed = Number(row.type) === 2 || String(points[0]) === String(points.at(-1))
    if (closed && String(points[0]) === String(points.at(-1))) points.pop()
    return { id: row.id, points, closed, remark: row.remark || '' }
  })
}

export async function downloadMap(map: string) {
  const wan = useWanClient()
  const archive = await wan.rpc('nav_query', { op: 'export', map })
  const data = wan.demo.value ? JSON.stringify(archive) : Uint8Array.from(atob(archive.base64), c => c.charCodeAt(0))
  const link = document.createElement('a')
  link.href = URL.createObjectURL(new Blob([data], { type: 'application/octet-stream' }))
  link.download = wan.demo.value ? map + '.demo.json' : archive.name || map + '.map'
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(link.href), 30_000)
}

export async function uploadMap(file: File, progress: (s: string) => void) {
  if (!file.size || file.size > 32 * 1024 * 1024) throw new Error('请选择不超过 32 MiB 的非空地图包')
  const wan = useWanClient()
  const epoch = wan.epoch.value
  if (wan.demo.value) {
    const demo = JSON.parse(await file.text())
    if (!wan.demo.value) throw new Error('已退出演示')
    return wan.rpc('nav_task', { op: 'import', demo })
  }
  if (file.name.endsWith('.demo.json')) throw new Error('演示地图不能导入底盘')
  const id = crypto.randomUUID()
  const bytes = new Uint8Array(await file.arrayBuffer())
  // 单条 RPC 限长 60000 字节。逐片确认，不把大文件一次塞满控制通道。
  for (let offset = 0; offset < bytes.length; offset += 36_000) {
    if (wan.epoch.value !== epoch) throw new Error('控制权已变化，已停止上传')
    const part = bytes.subarray(offset, offset + 36_000)
    const chunk = btoa(String.fromCharCode(...part))
    const received = await wan.rpc('nav_query', { op: 'upload', id, offset, chunk })
    if (received !== offset + part.length) throw new Error('地图分片长度不符，请重新导入')
    progress('上传中 ' + Math.floor(received * 100 / bytes.length) + '%')
  }
  if (wan.epoch.value !== epoch) throw new Error('控制权已变化，已停止上传')
  return wan.rpc('nav_task', { op: 'import', name: file.name, id, size: bytes.length })
}

export type StopPoint = { id: number, pointName: string, pointSn: string, type: string, remark?: string,
  x: number, y: number, angle: number }
export type Route = { id: number, pathName: string, pathSn: string, points: string[], remark?: string }
export type Graph = Record<string, Record<string, number>>
export type Road = { id: number, graph: Graph, remark?: string }
export type Floor = { name: string, width: number, height: number, trace?: { x: number, y: number }[], erased?: XY[][] }
export type Plan = { points: StopPoint[], routes: Route[], roads: Road[], walls: Wall[] }
export type Editor = 'edit' | 'point' | 'route' | 'road' | 'debug'

export function readRoutes(rows: any[]): Route[] {
  return rows.map(row => {
    const points = typeof row.points === 'string' ? JSON.parse(row.points) : row.points
    if (!Array.isArray(points) || !points.every(x => typeof x === 'string')) throw new Error('路径点序列格式错误')
    return { ...row, points }
  })
}

export function readRoads(rows: any[]): Road[] {
  return rows.map(row => {
    const graph = typeof row.graph === 'string' ? JSON.parse(row.graph) : row.graph
    if (!graph || typeof graph !== 'object' || !Object.values(graph).every(edges =>
      edges && typeof edges === 'object' && Object.values(edges).every(Number.isFinite))) throw new Error('路网格式错误')
    return { ...row, graph }
  })
}
