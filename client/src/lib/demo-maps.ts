import { readRoads, readRoutes, readWalls, type Graph, type XY, type StopPoint, type Route, type Road } from './map-files'

type Position = { x: number, y: number, angle: number }

export class DemoMap {
  points: StopPoint[] = [
    { id: 1, pointName: '接待处', pointSn: 'A', type: '0', x: 105, y: 330, angle: 270 },
    { id: 2, pointName: '展示区', pointSn: 'B', type: '0', x: 560, y: 110, angle: 180 },
    { id: 3, pointName: '入口', pointSn: 'C', type: '0', x: 340, y: 390, angle: 270 },
  ]
  routes: Route[] = [{ id: 1, pathName: '展厅导览', pathSn: 'R1', points: ['C', 'A', 'B'] }]
  roads: Road[] = [{id: 1, graph: { A: { C: 243 }, C: { A: 243, B: 356 }, B: { C: 356 } }, remark: '展厅主路'}]
  walls: { id: number, data: XY[], type: string, remark: string }[] = []
  erased: XY[][] = []
  trace: Position[] = []

  static load(file: any) {
    if (file?.format !== 'ip-demo-1' || typeof file.name !== 'string' || !file.name.trim()) throw new Error('请选择演示版导出的地图')
    const m = new DemoMap()
    const valid = (p: Position) => p && Number.isFinite(p.x) && Number.isFinite(p.y) && Number.isFinite(p.angle)
    const isRow = (r: any) => Number.isSafeInteger(r?.id) && (r.remark == null || typeof r.remark === 'string')
    if (!file.trace.every(valid) || !file.points.every((p: StopPoint) => isRow(p) && valid(p) &&
        typeof p.pointName === 'string' && typeof p.pointSn === 'string') ||
        !file.routes.every((r: Route) => isRow(r) && typeof r.pathName === 'string' && typeof r.pathSn === 'string') ||
        !file.roads.every(isRow) || !file.walls.every(isRow) ||
        !file.erased.every((poly: XY[]) => poly.every(pt => pt.length === 2 && pt.every(Number.isFinite)))) throw new Error('演示地图数据不完整')
    readWalls(file.walls)
    m.points = file.points
    m.trace = file.trace
    m.erased = file.erased
    m.walls = file.walls
    m.roads = readRoads(file.roads)
    m.routes = readRoutes(file.routes)
    return m
  }

  edit(p: Record<string, any>) {
    if (p.op === 'erase') {
      this.erased.push(p.points)
      return
    }
    const [kind, action] = p.op.split('_')
    const rows = ({wall:this.walls, point:this.points, road:this.roads, route:this.routes} as Record<string, any[]>)[kind]
    const index = rows.findIndex(item => item.id === p.id)
    if (action === 'delete') {
      if (index >= 0) rows.splice(index, 1)
      return
    }
    const { op, map, ...row } = p
    const item = kind === 'wall' ? {data: p.points, type: p.closed ? '2' : '1', remark:p.remark} : row
    item.id = p.id ?? Math.max(0, ...rows.map(r => r.id)) + 1
    rows[index < 0 ? rows.length : index] = item
  }

  route(id: number): Position[] {
    const route = this.routes.find(r => r.id === id)
    if (!route) throw new Error('未找到路径')
    return route.points.map(sn => {
      const point = this.points.find(p => p.pointSn === sn)
      if (!point) throw new Error('路径缺少点位：' + sn)
      return point
    })
  }

  viaRoad(from: XY, dest: Position): Position[] {
    const graph: Graph = Object.create(null)
    for (const road of this.roads) {
      for (const [a, edges] of Object.entries(road.graph)) {
        graph[a] = { ...graph[a], ...edges }
      }
    }
    const nodes = new Set(Object.entries(graph).flatMap(([a, edges]) => [a, ...Object.keys(edges)]))
    const points = this.points.filter(p => nodes.has(p.pointSn))
    if (!points.length) throw new Error('请先绘制路网')
    const nearest = (x:number, y:number) => [...points].sort((a,b) =>
      Math.hypot(x-a.x,y-a.y)-Math.hypot(x-b.x,y-b.y))[0].pointSn
    const start = nearest(...from), end = nearest(dest.x, dest.y)
    const cost = new Map([[start, 0]])
    const prev = new Map<string, string>()
    while (nodes.size) {
      const a = [...nodes].filter(k => cost.has(k)).sort((a,b) => cost.get(a)!-cost.get(b)!)[0]
      if (a == null) throw new Error('路网中没有可达路线')
      if (a === end) break
      nodes.delete(a)
      for (const [b,w] of Object.entries(graph[a] ?? {})) {
        const next = cost.get(a)! + w
        if (nodes.has(b) && next < (cost.get(b) ?? Infinity)) {
          cost.set(b, next)
          prev.set(b, a)
        }
      }
    }
    const path = [dest]
    for (let k:string|undefined=end; k!=null; k=prev.get(k)) {
      const p = points.find(p => p.pointSn === k)
      if (!p) throw new Error('路网缺少点位')
      path.unshift(p)
    }
    return path
  }
}

export function demoLaser(x:number,y:number, angle:number) {
  // 仅用于演示传感器图层，按射线与展厅边界的交点绘制。
  x = Math.max(18, Math.min(662, x))
  y = Math.max(18, Math.min(425, y))
  function scan(offset:number, span:number) {
    return Array.from({length:161}, (_, i) => {
      const rad = (angle + offset + (i/160 - .5)*span) * Math.PI/180
      const dx = Math.cos(rad), dy = Math.sin(rad)
      const t = Math.min(dx ? (dx > 0 ? 662-x : 18-x)/dx : Infinity, dy ? (dy > 0 ? 425-y : 18-y)/dy : Infinity)
      return [x+t*dx,y+t*dy]
    })
  }
  return {front:scan(0,175),back:scan(180,175),camera:scan(0,60)}
}
