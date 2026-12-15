"""在 Blender 后台运行：blender -b --factory-startup -P model/build.py。"""

import bpy
import bmesh
import json
import struct
import sys
from math import sin, cos, pi, tau, exp, sqrt, radians, atan2
from pathlib import Path

import numpy as np
from mathutils import Vector

out = Path(__file__).resolve().parent
root = out.parent
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene
scene.name = "IP · 冰蓝外壳 V2"
bpy.context.preferences.filepaths.save_version = 0
quick = "draft" in sys.argv


# 正视图以脸中线为横坐标原点，向下为第二维，第三维朝向观察者。
def world(p):
    x, h, d = p
    return Vector((x, -d, 698 - h)) * 0.0024


def paint(name, color, rough=0.4, metal=0):
    c = tuple((int(color[i : i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4)) + (1,)
    m = bpy.data.materials.new(name)
    m.diffuse_color = c
    bs = m.node_tree.nodes.get("Principled BSDF")
    bs.inputs["Base Color"].default_value = c
    bs.inputs["Roughness"].default_value = rough
    bs.inputs["Metallic"].default_value = metal
    return m


hair = paint("霜雪", "f3f5ff", 0.375)
shade = paint("银蓝", "dce6ff", 0.38)
dark = paint("发里", "238fc5")
skin = paint("瓷", "ffdfd1", 0.61)
lip = paint("浅笑", "924551")
coat = paint("雪白", "fafaff", 0.41)
plum = paint("冰蓝", "079ce0", 0.28, 0.16)
silk = paint("月白", "f5f6ff", 0.38)
hem = paint("下摆", "ebefff", 0.43)
cord = paint("晴蓝", "00b9fc", 0.245, 0.23)
boot = coat
white = paint("白瓷", "fdfdff", 0.28)
sole = paint("鞋底", "116392")
jade = paint("猫 · 白瓷", "f9faff", 0.29)
mint = paint("冰灯", "53f3ff", 0.22)
teal = paint("靛蓝", "184d87", 0.3, 0.32)
glass = paint("透镜", "081a3a", 0.27, 0.1)
rubber = paint("胎面", "1d2740", 0.55)
hub = paint("机银", "9bb7df", 0.31, 0.53)
navy = paint("深海", "182748", 0.36, 0.25)
for m in [hair, shade]:
    nodes = m.node_tree.nodes
    vertex = nodes.new("ShaderNodeVertexColor")
    vertex.layer_name = "冰染"
    vertex.location = (-480, 240)
    m.node_tree.links.new(vertex.outputs["Color"], nodes["Principled BSDF"].inputs["Base Color"])
bs = mint.node_tree.nodes.get("Principled BSDF")
bs.inputs["Emission Color"].default_value = mint.diffuse_color
bs.inputs["Emission Strength"].default_value = 1.4


def collection(name):
    c = bpy.data.collections.new(name)
    scene.collection.children.link(c)
    return c


parts = collection("外壳 · 可动部件")
setpieces = collection("摄影棚")
with (root / "client/src/assets/robot.glb").open("rb") as f:
    f.seek(12)
    length, _ = struct.unpack("<II", f.read(8))
    axes = {
        n["name"]: n["extras"]["axis"]
        for n in json.loads(f.read(length))["nodes"]
        if "axis" in n.get("extras", {})
    }

origins = {None: Vector()}


def joint(name, xyz, parent=None):
    ob = bpy.data.objects.new(name, None)
    parts.objects.link(ob)
    ob.parent = parent
    origins[ob] = world(xyz)
    ob.location = origins[ob] - origins[parent]
    ob.empty_display_size = 0.013
    if name in axes:
        ob["axis"] = axes[name]
    return ob


frame = joint("frame", (0, 653, 0))
waist = joint("waist", (0, 402, 0), frame)
waist["axis"] = [0, 1, 0]
yaw = joint("yaw", (0, 308, 0), waist)
head = joint("pitch", (0, 273, 0), yaw)
group = head


def mesh(name, verts, faces, mat):
    data = bpy.data.meshes.new(name)
    data.from_pydata([world(v) - origins[group] for v in verts], [], faces)
    bm = bmesh.new()
    bm.from_mesh(data)
    bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    bm.to_mesh(data)
    bm.free()
    data.update()
    data.materials.append(mat)
    data.polygons.foreach_set("use_smooth", [True] * len(data.polygons))
    if mat in (hair, shade):
        # 发梢的蓝色沿发束过渡；用顶点色让 GLB 可在普通查看器里复现。
        attr = data.color_attributes.new("冰染", "FLOAT_COLOR", "POINT")
        xyz = np.array(verts)
        y = xyz[:, 1]
        mix = np.clip((y - 164) / 96, 0, 1)
        if name in ("额发中", "额发梢", "额发右", "薄刘海", "侧刘海"):
            mix *= 0.18
        if name == "发尾":
            mix = np.clip((y - 195) / 118, 0, 1)
        mix = (mix * mix * (3 - 2 * mix))[:, None]
        sky = (0.002, 0.62, 1, 1) if mat == hair else (0.003, 0.31, 0.75, 1)
        color = (1 - mix) * np.array(mat.diffuse_color) + mix * np.array(sky)
        attr.data.foreach_set("color", color.astype(np.float32).ravel())
    ob = bpy.data.objects.new(name, data)
    ob.parent = group
    parts.objects.link(ob)
    return ob


def loft(name, rings, mat, loop=False):
    n = len(rings[0])
    total = n * len(rings)
    faces = []
    for i in range(0, total if loop else total - n, n):
        for j in range(n):
            a, b = i + j, i + (j + 1) % n
            faces.append((a, b, (b + n) % total, (a + n) % total))
    if not loop:
        faces.extend([tuple(reversed(range(n))), tuple(range(total - n, total))])
    return mesh(name, [v for ring in rings for v in ring], faces, mat)


def spline(keys, steps=5):
    p = np.array([keys[0], *keys, keys[-1]], float)
    result = []
    for i in range(len(keys) - 1):
        a, b, c, d = p[i : i + 4]
        for j in range(steps):
            u = j / steps
            result.append(
                b + 0.5 * u * ((c - a) + u * ((2 * a - 5 * b + 4 * c - d) + u * (3 * b - a - 3 * c + d)))
            )
    return result + [p[-2]]


def angles(n):
    return [i * tau / n for i in range(n)]


def body(name, mat, profile, x=0, depth=0, warp=None, n=56, steps=4):
    rings = []
    for h, w, r, *offset in spline(profile, steps):
        row = []
        for a in angles(n):
            point = (x + w * sin(a), h, depth + (offset[0] if offset else 0) + r * cos(a))
            row.append(warp(*point, a) if warp else point)
        rings.append(row)
    return loft(name, rings, mat)


def ball(name, mat, center, size, n=24, turn=0):
    x, h, d = center
    w, b, r = size

    def pt(a, t):
        u, v = w * cos(t) * sin(a), b * sin(t)
        return (
            x + u * cos(turn) - v * sin(turn),
            h + u * sin(turn) + v * cos(turn),
            d + r * cos(t) * cos(a),
        )

    return loft(name, [[pt(a, t) for a in angles(n)] for t in np.linspace(-1.54, 1.54, n // 2 + 1)], mat)


def tube(name, mat, keys, n=12, loop=False, steps=4):
    path = np.array(spline(keys, steps) if not loop else keys)
    vs = path[:, :3]
    rings = []
    for i, (x, h, d, r) in enumerate(path):
        v = Vector(vs[(i + 1) % len(vs)] if loop else vs[min(i + 1, len(vs) - 1)])
        v -= Vector(vs[i - 1 if i or loop else 0])
        v.normalize()
        u = Vector((0, 1, 0)) if loop else (v.orthogonal() if not i else u)
        u = (u - u.dot(v) * v).normalized()
        w = v.cross(u)
        rings.append([Vector((x, h, d)) + float(r) * (u * cos(a) + w * sin(a)) for a in angles(n)])
    return loft(name, rings, mat, loop)


def piping(name, mat, w, r, h, radius, x=0, d=0, wave=lambda a: 0):
    tube(
        name, mat, [(x + w * sin(a), h + wave(a), d + r * cos(a), radius) for a in angles(96)], 10, True
    )


# 同一个坐标控制脸部曲面和七层眼屏，瞳距不随眼睛开度变化。
eye_x, eye_y = 35, 247
eye_w, eye_h = 68, 82


def porcelain():
    folder = root / "eyes/assets"
    cfg = json.loads((folder / "eye.json").read_text())
    layers = []
    for filename in cfg["textures"]:
        img = bpy.data.images.load(str(folder / filename))
        w, h = img.size
        pixels = np.empty(w * h * 4, np.float32)
        img.pixels.foreach_get(pixels)
        layers.append(pixels.reshape(h, w, 4))

    y, x = np.mgrid[0:640, 0:1152]
    y = 310 - (y + 0.5) * 110 / 640
    x = (x + 0.5) * 200 / 1152 - 100
    base = np.full((*x.shape, 3), skin.diffuse_color[:3])
    blush = np.exp(-(((abs(x) - 44) / 14) ** 2) - ((y - 269) / 6.1) ** 2)
    base += blush[..., None] * [0, -0.294, -0.12]
    u = (abs(x) - eye_x) / eye_w
    v = (eye_y - y) / eye_h
    # 抬起眼睑中段，让外眼角保持原来的高度；虹膜和高光不随眼眶镜像。
    lid = v + 0.64 * u**2
    gaze = (abs(x) - eye_x + 1.4) * np.sign(x) / 78

    def sample(i, s, t):
        return layers[i][
            np.clip(((t + 0.5) * h).astype(int), 0, h - 1),
            np.clip(((s + 0.5) * w).astype(int), 0, w - 1),
        ]

    def over(rgb, px):
        a = px[:, :, 3:]
        return rgb * (1 - a) + px[:, :, :3] * a

    socket = sample(3, u, v + 0.48 * u**2)
    iris = sample(0, gaze * (1 + 2.5 * v**2), v + 0.006)
    # 在上睫毛下加深虹膜，留住下半部的透光。
    light = np.clip((0.04 - v) * 6.4, 0, 1)[..., None]
    iris[:, :, :3] *= [0.072, 0.265, 0.58] + light * [0.06, 0.68, 1.5]
    inset = over(socket[:, :, :3], iris)
    inset = over(inset, sample(1, gaze / 1.72, v / 1.4))
    # 靠近睫毛的遮光、弧形反光和画稿一起烘焙，转头时反光不会浮在脸外。
    shadow = np.clip((lid - 0.015) * 5.2, 0, 0.73)
    inset *= 1 - shadow[:, :, None]
    shine = np.clip((1 - ((gaze + 0.079) / 0.026) ** 2 - ((v - 0.096) / 0.031) ** 2) * 2, 0, 1)
    inset += shine[..., None] * [1.3, 1.56, 1.9]
    highlights = sample(2, gaze - 0.058, v + 0.004)
    highlights[:, :, 3] *= np.clip(1 + 4 * v, 0.18, 1)
    inset = over(inset, highlights)
    base += (inset - base) * socket[:, :, 3:]
    base = over(base, sample(5, u, v + 0.48 * u**2))
    base = over(base, sample(4, u, lid))
    base = over(base, sample(6, u * 0.77, v - 0.046))

    image = bpy.data.images.new("眼屏 · 定睛", x.shape[1], x.shape[0], alpha=False)
    image.pixels.foreach_set(np.dstack((base, np.ones_like(x))).astype(np.float32).ravel())
    image.pack()
    m = skin.copy()
    m.name = "瓷 · 眼屏"
    nodes = m.node_tree.nodes
    tex = nodes.new("ShaderNodeTexImage")
    tex.image = image
    tex.location = (-560, 240)
    m.node_tree.links.new(tex.outputs["Color"], nodes["Principled BSDF"].inputs["Base Color"])
    return m


# 下半脸单独向前收拢：下巴在嘴的下方，不沿球面退回颈部。
face_profile = [
    (114, 3, 3, 7),
    (127, 48, 41, 7),
    (154, 76, 66, 7),
    (191, 89, 80, 7),
    (222, 89, 82, 7),
    (243, 84, 79, 8),
    (258, 81, 75, 10),
    (268, 77, 70, 13),
    (276, 70, 63, 17),
    (283, 59, 53, 22),
    (290, 44, 41, 28),
    (296, 25, 25, 35),
    (298.5, 12, 13, 39),
    (299.2, 2, 3, 41),
]


def face_shape(x, h, d, a):
    c = max(0, cos(a))
    # 正面轻微展平，避免转头时远侧眼睛被球面压窄。
    plane = 27 * sin(a) ** 2 * exp(-(((h - 245) / 44) ** 2))
    cheek = 2.25 * exp(-(((abs(x) - 43) / 20) ** 2) - ((h - 268) / 10) ** 2)
    nose = 3.8 * exp(-((x / 4.5) ** 2) - ((h - 265) / 4) ** 2)
    eye = 1.4 * exp(-(((abs(x) - eye_x) / 18) ** 2) - ((h - eye_y) / 17) ** 2)
    return x, h, d + (plane + cheek + nose + eye) * c


face = body("面颊", porcelain(), face_profile, warp=face_shape, n=160, steps=9)
uv = face.data.uv_layers.new()
for lp in face.data.loops:
    v = (face.data.vertices[lp.vertex_index].co + origins[head]) / 0.0024
    uv.data[lp.index].uv = (
        (0.5 + v.x / 200 if v.y < 0 else 0.02),
        max(0.001, min(0.999, (v.z - 388) / 110)),
    )


def face_depth(x, h):
    profile = np.array(spline(face_profile, 24))
    w, r, center = [np.interp(h, profile[:, 0], col) for col in profile.T[1:]]
    a = atan2(x, sqrt(w * w - x * x))
    return face_shape(x, h, center + r * cos(a), a)[2]


tube(
    "浅笑",
    lip,
    [
        (x, h, face_depth(x, h) + 0.25, r)
        for x, h, r in [
            (-9.2, 275.25, 0.14),
            (-5.4, 277.4, 0.75),
            (0, 278.1, 0.89),
            (5.4, 277.4, 0.75),
            (9.2, 275.25, 0.14),
        ]
    ],
)


# 发尾顺着头部的横截面展开，背后的发片各自有弧度，转到侧面仍能看到分束。
def crown(x, h, d, a):
    f = max(0, cos(a))
    return x, h - max(0, h - 157) * f**2 * 0.91, d


body(
    "内发帽",
    shade,
    [
        (101, 3, 3),
        (111, 38, 35),
        (138, 73, 68),
        (170, 94, 86),
        (214, 103, 96),
        (260, 99, 90),
        (291, 95, 84),
        (305, 89, 79),
        (309, 81, 70),
    ],
    depth=-8,
    warp=crown,
    n=80,
)
for i in range(-6, 7):
    theta = pi + i * 0.267
    delta = cos(i * 2.7)
    rows = spline(
        [
            (99, 2, 1, 2),
            (108, 42, 10, 7),
            (135, 77, 16, 10),
            (172, 95, 17, 11),
            (221, 99, 18, 10),
            (259, 101, 17, 11),
            (287, 107, 16, 10),
            (307, 116 + delta * 3, 13, 9),
            (316 + delta * 4, 116 + delta * 4, 7, 5),
            (323 + delta * 4, 107 + delta * 6, 0.5, 0.6),
        ]
    )
    rings = []
    for h, d, w, t in rows:
        a = theta + 0.03 * sin(h / 34 + i) + delta * 0.04 * max(0, (h - 270) / 50)
        row = []
        for k in angles(24):
            u = w * sin(k)
            r = d + t * cos(k) * (1 + 0.06 * cos(5 * k))
            row.append((r * sin(a) + u * cos(a), h, -6 + (r * cos(a) - u * sin(a)) * 0.93))
        rings.append(row)
    loft("发尾", rings, [hair, shade, hair][i % 3])


def lock(name, mat, keys, side=1, tilt=0, grooves=0.045):
    rows = np.array(spline(keys, 6))
    rings = []
    for (x, h, d, w, t), (dx, dh) in zip(rows, np.gradient(rows[:, :2], axis=0)):
        a = atan2(dx, dh)
        ring = []
        for k in angles(36):
            u = w * sin(k)
            v = t * cos(k) * (1 + grooves * (cos(6 * k + 0.5) + 0.45 * cos(11 * k)))
            ring.append((side * (x + u * cos(a)), h - u * sin(a), d + v - u * tilt))
        rings.append(ring)
    loft(name, rings, mat)


for s in (-1, 1):
    lock(
        "外鬓",
        shade,
        [
            (99, 205, 0, 6, 17),
            (98, 247, 10, 10, 23),
            (99, 275, 17, 11, 19),
            (107, 302, 17, 9, 13),
            (106, 315, 20, 5, 7),
            (99, 321, 25, 0.4, 0.4),
        ],
        s,
    )
    lock(
        "耳侧",
        hair,
        [
            (78, 205, 27, 15, 13),
            (83, 248, 32, 16, 20),
            (79, 283, 38, 13, 16),
            (70, 301, 48, 8, 10),
            (53, 313, 58, 0.35, 0.4),
        ],
        s,
        0.45,
    )
    lock(
        "颞发",
        hair,
        [
            (-4, 110, 2, 3, 10),
            (28, 109, 7, 13, 34),
            (64, 126, 8, 15, 46),
            (86, 154, 8, 14, 55),
            (98, 191, 9, 10, 52),
            (98, 224, 12, 9, 46),
            (96, 246, 13, 7, 33),
            (88, 266, 17, 0.5, 3),
        ],
        s,
        0.45,
    )
    lock(
        "侧刘海",
        hair,
        [
            (0, 114, 48, 6, 10),
            (18, 136, 73, 18, 15),
            (36, 170, 81, 19, 17),
            (50, 202, 81, 14, 16),
            (56, 223, 78, 8, 12),
            (64, 240, 75, 0.32, 0.46),
        ],
        s,
        0.47,
    )
    lock(
        "鬓发",
        hair,
        [
            (-4, 117, 23, 3, 12),
            (7, 108, 32, 11, 32),
            (25, 112, 37, 14, 33),
            (49, 132, 48, 16, 34),
            (69, 158, 53, 17, 33),
            (81, 188, 54, 18, 30),
            (84, 218, 54, 18, 29),
            (78, 240, 57, 16, 27),
            (63, 265, 66, 9, 17),
            (40, 274, 78, 0.45, 0.45),
        ],
        s,
        0.47,
        0.067,
    )
    lock(
        "挑染",
        hair,
        [
            (1, 114, 45, 0.4, 1),
            (25, 117, 59, 4, 7),
            (53, 143, 72, 5, 8),
            (71, 175, 77, 4, 9),
            (81, 210, 78, 3.5, 7),
            (79, 236, 76, 2, 5),
            (70, 258, 75, 0.3, 0.3),
        ],
        s,
        0.42,
    )
lock(
    "薄刘海",
    shade,
    [
        (-6, 132, 66, 4, 5),
        (-20, 167, 86, 12, 10),
        (-21, 200, 92, 7, 9),
        (-18, 218, 91, 4, 6),
        (-12, 228, 91, 0.2, 0.6),
    ],
)
lock(
    "额发右",
    hair,
    [
        (1, 113, 51, 3, 4),
        (11, 151, 84, 14, 11),
        (18, 185, 91, 15, 13),
        (20, 202, 94, 8, 10),
        (17, 224, 95, 0.45, 0.45),
    ],
)
lock(
    "额发中",
    hair,
    [
        (-1, 110, 47, 4, 9),
        (-5, 142, 82, 17, 13),
        (-6, 173, 93, 21, 15),
        (-4, 201, 98, 15, 13),
        (-1, 219, 98, 9, 10),
        (8, 235, 96, 0.4, 0.45),
    ],
    tilt=0.1,
)
lock(
    "额发梢",
    hair,
    [(0, 147, 74, 0.5, 1), (6, 177, 94, 9, 11), (12, 203, 100, 7, 9), (14, 224, 99, 0.2, 0.4)],
)

# 让碎发沿主发束掠过，不遮住瞳孔。
lock(
    "额发细束",
    hair,
    [
        (-14, 136, 80, 0.25, 0.3),
        (-14, 155, 100, 1.6, 1.8),
        (-9, 175, 108, 2.1, 2.8),
        (1, 190, 110, 2.1, 2.8),
        (16, 201, 107, 1.6, 2.2),
        (29, 206, 101, 0.15, 0.15),
    ],
)
lock(
    "额发细束",
    hair,
    [
        (-15, 138, 86, 0.2, 0.2),
        (-13, 160, 101, 1.5, 2),
        (-2, 179, 109, 1.6, 2.5),
        (12, 187, 105, 1.6, 2.5),
        (23, 189, 100, 0.12, 0.15),
    ],
)
lock(
    "额角",
    hair,
    [(-24, 149, 78, 0.1, 0.2), (-29, 178, 92, 3, 3), (-28, 205, 96, 2.1, 2.2), (-23, 221, 94, 0.1, 0.1)],
)

group = waist
body("颈", skin, [(279, 18, 16), (306, 17, 16), (321, 20, 18)])


# 裙边前短后长，外层前摆开衩。
def skirt(x, h, d, a):
    fall = (h - 390) / 100
    tuck = 1 + 0.037 * fall * cos(10 * a)
    split = 1 / (1 + exp(60 * (abs(a if a < pi else a - tau) - 0.44)))
    return x * tuck, h + fall * (3 * cos(8 * a) + 2 * cos(13 * a) - 17 * split), d * tuck


skirt_group = group = joint("skirt", (0, 399, 0), frame)
body(
    "裙里",
    silk,
    [(412, 39, 28), (450, 57, 42), (480, 69, 49), (484, 68, 49), (485, 62, 46)],
    warp=skirt,
    n=144,
)
body(
    "百褶裙",
    hem,
    [
        (413, 44, 32),
        (439, 57, 41),
        (459, 70, 52),
        (478, 84, 61),
        (488, 89, 65),
        (491, 88, 64),
        (492, 80, 59),
    ],
    warp=skirt,
    n=144,
)
body(
    "裙摆嵌边",
    teal,
    [(451, 67, 52), (460, 72, 55), (462, 72, 55), (464, 71, 54), (464, 67, 51)],
    warp=skirt,
    n=144,
)
# 同一片裙布上的色带共用顶点，避免开衩位置穿面。
skirt_panel = body(
    "罩裙",
    silk,
    [
        (386, 42, 32),
        (404, 47, 36),
        (430, 59, 46),
        (445, 68, 54),
        (451, 71, 56),
        (459, 73, 57),
        (462, 72, 56),
        (463, 68, 52),
    ],
    warp=skirt,
    n=144,
)
skirt_panel.data.materials.append(cord)
for p in skirt_panel.data.polygons:
    if p.index >= 12 * 144:
        p.material_index = 1
for s in (-1, 1):
    group = skirt_group
    tube(
        "裙褶",
        teal,
        [
            (s * x, h, d, r)
            for x, h, d, r in [
                (21, 401, 32, 1),
                (24.5, 417, 36, 1.5),
                (28, 433, 42, 1.9),
                (30, 441, 46, 1.7),
                (32, 447, 45, 0.1),
            ]
        ],
    )
    x = 37 * s
    group = joint("left_boot" if s == 1 else "right_boot", (x, 486, 0), frame)
    body("腿", skin, [(461, 22, 22), (490, 21, 20), (518, 19, 18)], x)
    body(
        "短靴",
        boot,
        [
            (496, 20, 20, 0),
            (499, 22, 21, 0),
            (513, 22, 22, 1),
            (519, 23, 27, 7),
            (529, 24, 31, 9),
            (535, 22, 29, 9),
        ],
        x,
    )
    body("鞋底", sole, [(527, 23, 30, 9), (530, 25, 32, 9), (535, 25, 32, 9), (537, 23, 31, 9)], x)
    piping("沿条", cord, 24.8, 32, 530, 1.5, x, 9)
    ball("鞋头", boot, (x, 523, 20), (23, 10, 21))
    piping("靴口", plum, 20.7, 20.7, 501, 2, x)
    for h in [507, 513]:
        tube(
            "搭带",
            cord,
            [(x + 21 * sin(a), h + 2 - 4 * cos(a), 22 * cos(a), 2.1) for a in np.linspace(-1.5, 1.5, 9)],
        )
    ball("靴扣", plum, (x + s * 15, 509, 18), (4, 5, 3))
    group = frame

group = joint("jacket", (0, 322, 0), waist)
body(
    "上衣",
    coat,
    [
        (302, 22, 19),
        (312, 41, 30),
        (323, 49, 35),
        (341, 44, 35),
        (358, 40, 33),
        (378, 46, 36),
        (397, 54, 40),
        (401, 53, 39),
        (402, 46, 34),
    ],
)
piping("衣缘", cord, 53, 39, 399, 2.6)

body("立领", coat, [(300, 21, 19), (303, 27, 23), (309, 29, 26), (321, 23, 20)])
for s in (-1, 1):
    tube(
        "翻领",
        silk,
        [
            (0, 321, 35, 4),
            (s * 14, 316, 31, 8),
            (s * 33, 313, 17, 9),
            (s * 38, 311, 0, 8),
            (s * 24, 311, -21, 9),
            (0, 312, -26, 8),
        ],
    )
    tube(
        "领边",
        cord,
        [(s * 1, 323, 39, 1.7), (s * 14, 319, 39, 2.6), (s * 32, 315, 26, 2.6), (s * 41, 313, 9, 2.2)],
    )
    tube(
        "襟边",
        cord,
        [
            (s * 4, 322, 36, 2.25),
            (s * 4, 343, 35, 2.05),
            (s * 4, 358, 33, 2.05),
            (s * 4, 377, 36, 2.05),
            (s * 7, 393, 39.5, 2.05),
            (s * 10, 399, 39, 1.5),
            (s * 19, 400, 36, 1),
        ],
    )
for h, d in [(339, 35), (355, 33.1), (373, 35.4)]:
    for s in (-1, 1):
        tube(
            "如意盘扣",
            cord,
            [
                (s * 1, h - 1, d + 2, 1.6),
                (s * 10, h - 2, d + 1, 1.9),
                (s * 12, h, d + 1, 1.9),
                (s * 10, h + 2, d + 1, 1.9),
                (s * 1, h + 1, d + 2, 1.6),
            ],
        )
    ball("扣珠", plum, (0, h, d + 4), (3.8, 3.8, 3.6))

for side, s in [("left", 1), ("right", -1)]:
    group = joint(side + "_arm0", (s * 47, 330, 0), waist)
    ball("肩", coat, (s * 51, 338, 0), (15.8, 17, 16))
    group = joint(side + "_arm1", (s * 53, 342, 0), group)
    tube(
        "上袖",
        coat,
        [
            (s * 48, 332, 0, 14),
            (s * 55, 340, 0, 16),
            (s * 61, 355, 0, 15.5),
            (s * 69, 374, 0, 16),
            (s * 70, 378, 0, 14),
        ],
        32,
    )
    ball("袖章", cord, (s * 61, 348, 15.1), (5.5, 8, 2.15), turn=-s * 0.52)
    ball("袖章", cord, (s * 67, 362, 15), (5.5, 7, 2.1), turn=-s * 0.52)
    group = joint(side + "_arm2", (s * 69, 375, 0), group)
    ball("肘", coat, (s * 69, 376, 0), (14.6, 14.6, 14.6))
    tube(
        "下袖",
        coat,
        [
            (s * 69, 375, 0, 16.15),
            (s * 74, 386, 1, 17.4),
            (s * 78, 396, 2, 18.5),
            (s * 80, 403, 2, 18.9),
            (s * 81, 406, 3, 17.1),
            (s * 81.4, 407, 3, 13),
        ],
        32,
    )
    tube(
        "袖箍",
        cord,
        [(s * 79, 401, 2, 13), (s * 81, 407, 3, 13.8), (s * 85, 417, 4, 14.1), (s * 86, 419, 4, 12.5)],
        32,
    )
    tube("袖沿", plum, [(s * 85, 417, 4, 14.1), (s * 85.5, 418, 4, 14), (s * 86, 419, 4, 13)], 32)
    group = joint(side + "_arm3", (s * 84, 414, 4), group)
    ball("掌", skin, (s * 84, 425, 5), (9, 12, 9), turn=-s * 0.2)
    ball("拇指", skin, (s * 78, 425, 11), (3.6, 6.7, 4), turn=s * 0.4)
    for i in range(4):
        ball("指", skin, (s * (80 + 3.1 * i), 431 + cos(i - 1), 7), (2.6, 5.7, 5.2), turn=s * 0.23)


group = frame
profile = [
    (536, 51, 51),
    (539, 74, 68),
    (550, 96, 87),
    (570, 119, 104),
    (597, 143, 119),
    (624, 158, 128),
    (639, 159, 129),
    (654, 154, 126),
    (658, 142, 117),
]
body("猫车", jade, profile, n=108, steps=7)
body("踏台", teal, [(534, 59, 53), (536, 69, 62), (540, 74, 65), (543, 71, 62)], n=96)
piping("踏台灯带", mint, 69, 62, 537, 1.4)
body(
    "保险杠",
    white,
    [
        (651, 151, 125),
        (653, 168, 139),
        (657, 171, 141),
        (671, 171, 141),
        (675, 168, 138),
        (676, 152, 127),
    ],
    n=112,
)
piping("保险杠包边", plum, 170.9, 141, 657, 1.8)
piping("灯带", mint, 171, 141, 668, 1.5)
body("车底", rubber, [(672, 147, 121), (679, 141, 117), (680, 117, 95)])
rows = np.array(spline(profile, 28))


def shell(x, h):
    w, d = [np.interp(h, rows[:, 0], col) for col in rows.T[1:3]]
    return d * sqrt(max(0.001, 1 - (x / w) ** 2))


for s in (-1, 1):
    lock(
        "猫耳",
        jade,
        [
            (156, 542, -10, 3, 7),
            (148, 553, -10, 18, 22),
            (131, 576, -10, 31, 31),
            (112, 599, -10, 29, 30),
            (105, 607, -10, 6, 12),
        ],
        s,
        grooves=0,
    )
    lock(
        "耳心",
        cord,
        [
            (154, 552, 10, 1, 3),
            (146, 563, 12, 8, 8),
            (133, 579, 14, 15, 12),
            (119, 597, 13, 16, 11),
            (115, 600, 12, 2, 3),
        ],
        s,
        grooves=0,
    )

    def lens(name, mat, rings):
        result = []
        for radius, delta in rings:
            row = []
            for a in angles(72):
                x = s * (82 + radius * (35 * cos(a) + 4 * sin(a)))
                h = 610 + radius * (34 * sin(a) + 4 * cos(a))
                row.append((x, h, shell(x, h) + delta))
            result.append(row)
        loft(name, result, mat, True)

    lens("镜框", teal, [(1.06, -3), (1.062, 0.3), (1.04, 2.5), (1, 4), (0.92, 4), (0.9, 3), (0.88, -3)])
    lens(
        "前灯",
        glass,
        [(0.008, 10), (0.3, 9.65), (0.6, 7.85), (0.87, 4.1), (0.94, 1.5), (0.94, -1), (0.008, -1)],
    )
    lens("环灯", mint, [(0.81, 4), (0.81, 5.6), (0.79, 5.8), (0.77, 6.2), (0.77, 4)])

    for dx, h, r in [(-9, 598, 5), (1, 594, 2.25)]:
        x = s * 82 + dx
        ball("点光", white, (x, h, shell(x, h) + 9), (r, r, r))
    for j in (-1, 1):
        tube(
            "猫须",
            plum,
            [
                (x, h, shell(x, h) + 0.75, r)
                for x, h, r in [
                    (s * 117, 624 + 4 * j, 0.8),
                    (s * 126, 623 + 6 * j, 1.6),
                    (s * 135, 622 + 8 * j, 0.75),
                ]
            ],
        )
    tube(
        "嘴角",
        teal,
        [
            (x, h, shell(x, h) + 0.65, r)
            for x, h, r in [(0, 623, 1.6), (s * 6, 628, 1.8), (s * 13, 628, 1.7), (s * 18, 623, 0.75)]
        ],
    )
ball("猫鼻", cord, (0, 620, shell(0, 620)), (6, 4.2, 3))
for i, (x, d) in enumerate([(-71, 83), (-71, -83), (71, -83), (71, 83)]):
    group = joint("wheel" + str(i), (x, 675, d), frame)

    def wheel(name, mat, profile):
        loft(
            name,
            [[(x + w, 675 + r * sin(a), d + r * cos(a)) for a in angles(48)] for w, r in profile],
            mat,
        )

    wheel("车轮", rubber, [(-18, 16), (-17, 21), (-13, 23), (13, 23), (17, 21), (18, 16)])
    wheel("轮毂", hub, [(-19, 13), (-18, 16), (18, 16), (19, 13)])
    wheel("轴心", mint, [(-20, 5), (-19, 7), (19, 7), (20, 5)])
    for j in (-1, 0, 1):
        wheel(
            "胎纹", rubber, [(j * 9 - 2.5, 22), (j * 9 - 2, 23.6), (j * 9 + 2, 23.6), (j * 9 + 2.5, 22)]
        )

group = joint("Headphones", (0, 209, 0), head)
accessory = collection("可选 · 耳机")


def accessory_part(ob):
    parts.objects.unlink(ob)
    accessory.objects.link(ob)


accessory_part(group)
for name, mat, r, t, d in [
    ("头梁", navy, 115, 6, 0),
    ("镶银", hub, 120, 2.8, 0),
    ("流光", mint, 122, 1.2, 1),
]:
    tube(name, mat, [(r * sin(a), 208 - r * cos(a), d, t) for a in np.linspace(-1.48, 1.48, 21)], 20)
for s in [-1, 1]:

    def ear(name, mat, profile):
        loft(
            name,
            [[(s * x, 219 + r * sin(a), 9 + r * cos(a)) for a in angles(64)] for x, r in profile],
            mat,
        )

    tube("伸缩杆", navy, [(s * 108, 157, 3, 7), (s * 114, 176, 3, 7), (s * 119, 202, 3, 7)], 20)
    tube("卡箍", hub, [(s * 108, 157, 3, 7.5), (s * 110, 164, 3, 7.5)], 20)
    ear("耳罩", navy, [(91, 33), (94, 41), (98, 44), (110, 44), (114, 42), (116, 37)])
    ear("耳壳", white, [(113, 38), (115, 42), (117, 42.4), (124, 42), (127, 39), (128, 35)])
    ear("外盖", plum, [(127, 33), (129, 34), (131, 32), (133, 30), (134, 22)])
    ear("呼吸灯", mint, [(132, 27), (134, 26), (135, 24), (135, 22), (134, 20)])
    ear("中心盖", cord, [(134, 20), (136, 20), (137, 17), (138, 9), (138, 1)])
for ob in group.children:
    accessory_part(ob)

# 模型和摄影棚分离，GLB 只带外壳和关节。
bpy.context.view_layer.update()
if not quick:
    for ob in parts.objects:
        ob.select_set(True)
    bpy.ops.export_scene.gltf(filepath=str(out / "IP-Shell.glb"), use_selection=True, export_extras=True)
    bpy.ops.object.select_all(action="DESELECT")
bpy.context.view_layer.layer_collection.children[accessory.name].hide_viewport = True
accessory.hide_render = True

group = None
path = (
    [(698, 8000)]
    + [(98 + 600 * cos(a), -830 - 600 * sin(a)) for a in np.linspace(0, pi / 2, 41)]
    + [(-8000, -1430)]
)
floor = mesh(
    "柔光地台",
    [(x, h, d) for h, d in path for x in [-8000, 8000]],
    [(i, i + 1, i + 3, i + 2) for i in range(0, len(path) * 2 - 2, 2)],
    paint("背景", "74a6de", 0.86),
)
parts.objects.unlink(floor)
setpieces.objects.link(floor)
scene.world = bpy.data.worlds.new("天光")
scene.world.color = (0.32, 0.36, 0.55)
target = Vector((0, 0, 0.72))


def aim(ob, loc):
    ob.location = loc
    ob.rotation_euler = (target - ob.location).to_track_quat("-Z", "Y").to_euler()


def light(name, loc, power, size, color):
    data = bpy.data.lights.new(name, "AREA")
    data.energy, data.shape, data.size, data.color = power, "DISK", size, color
    ob = bpy.data.objects.new(name, data)
    setpieces.objects.link(ob)
    aim(ob, loc)


light("主光", (-2.2, -2.9, 3.4), 146, 1.85, (1, 0.89, 0.78))
light("补光", (2.5, -2, 1.8), 58, 2.3, (0.72, 0.89, 1))
light("轮廓", (1.2, 1.3, 2.7), 195, 1.6, (0.84, 1, 0.94))
light("眼神", (-0.18, -1.55, 1.28), 23, 1.12, (1, 0.885, 0.81))
cam = bpy.data.objects.new("正交相机", bpy.data.cameras.new("正交"))
setpieces.objects.link(cam)
scene.camera = cam
cam.data.type = "ORTHO"
cam.data.ortho_scale = 1.72


def angle(deg, pitch):
    a = radians(deg)
    aim(cam, (5 * sin(a), -5 * cos(a), target.z + 5 * sin(radians(pitch))))


scene.render.engine = "CYCLES"
scene.view_settings.view_transform = "AgX"
scene.view_settings.look = "AgX - High Contrast"
scene.cycles.samples = 6 if quick else 36
scene.cycles.max_bounces = 4
scene.cycles.use_denoising = True
scene.render.resolution_x = 720 if quick else 1200
scene.render.resolution_y = 864 if quick else 1440
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = "PNG"
for ob in setpieces.objects:
    ob.hide_set(True)
for area in bpy.context.screen.areas:
    if area.type == "VIEW_3D":
        sp = area.spaces.active
        sp.overlay.show_overlays = False
        sp.shading.type = "MATERIAL"
        sp.shading.studio_light = "studio.exr"
        sp.region_3d.view_distance = 2.55
        sp.region_3d.view_location = target
        sp.region_3d.view_rotation = Vector((-0.34, 0.94, -0.12)).to_track_quat("-Z", "Y")
        sp.region_3d.view_perspective = "ORTHO"
angle(22, 6)
if not quick:
    bpy.ops.wm.save_as_mainfile(filepath=str(out / "IP-Shell.blend"), compress=True)
prefs = bpy.context.preferences.addons["cycles"].preferences
prefs.compute_device_type = "OPTIX"
prefs.get_devices()
if any(dev.type == "OPTIX" for dev in prefs.devices):
    for dev in prefs.devices:
        dev.use = dev.type == "OPTIX"
    scene.cycles.device = "GPU"
for view, az, el in [("front", 0, 2.3), ("portrait", 20, 5), ("back", 149, 9), ("headset", 29, 5)]:
    angle(az, el)
    floor.rotation_euler.z = radians(az)
    accessory.hide_render = view != "headset"
    scene.render.filepath = str(out / (view + ".png"))
    bpy.ops.render.render(write_still=True)
