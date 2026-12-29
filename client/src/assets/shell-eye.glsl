uniform vec4 leftPose, rightPose;

// 对应 model/build.py 的面颊展开。GLB 已经翻转了 V 轴，画稿的 Y 正向朝下。
vec3 shellFace(vec2 uv) {
    vec2 xy = (uv - vec2(0.5, 0.0)) * vec2(200.0, 110.0);
    float side = xy.x > 0.0 ? 1.0 : -1.0;
    vec4 pose = side > 0.0 ? leftPose : rightPose;
    float light = dot(backdrop, vec3(0.2126, 0.7152, 0.0722));
    vec3 skin = vec3(1.0, 0.745, 0.646) * pow(backdrop / vec3(0.98, 0.94, 0.93), vec3(2.2));
    vec2 cheek = (vec2(abs(xy.x), xy.y) - vec2(44.0, 69.0)) / vec2(14.0, 6.1);
    skin *= vec3(1.0) - vec3(0.0, 0.395, 0.186) * exp(-dot(cheek, cheek));

    vec2 p = (xy - vec2(35.0 * side, 47.0)) / vec2(68.0, 82.0) * (2.0 * motion.w / (fit * 0.68));
    p = mat2(cos(roll), -sin(roll), sin(roll), cos(roll)) * p;
    p.x *= side;
    p.y += p.x * tilt;
    vec2 gaze = pose.xy * vec2(side, 1.0) * motion.xy;
    if (expression != 0) {
        vec3 ink = light > 0.3 ? vec3(0.014, 0.005, 0.021) : vec3(0.94, 0.89, 0.98);
        return mix(skin, ink, symbol(place(p - gaze, 3)));
    }

    float opening = clamp(pose.z, 0.0, 1.4);
    float pivot = motion.z;
    vec2 q = vec2(p.x, pivot + (p.y - pivot) / max(opening, 0.02));
    float arch = p.x * p.x / (2.0 * motion.w);
    vec4 socket = texture2D(layers[3], place(q - vec2(0.0, 0.48 * arch), 3));
    vec3 inner = over(skin, socket, enabled[3]);

    // 眼眶镜像，虹膜和高光仍朝同一光源。闭眼时用眼睑裁切。
    vec2 g = (q - gaze) / (2.0 * motion.w * irisScale);
    g.x = side * (g.x * 68.0 + 1.4) / 78.0;
    vec4 iris = texture2D(layers[0], vec2(g.x * (1.0 + 2.5 * g.y * g.y), g.y - 0.006) + 0.5);
    iris.rgb *= tint * (vec3(0.072, 0.265, 0.58) + vec3(0.06, 0.68, 1.5) * clamp((0.04 + g.y) * 6.4, 0.0, 1.0));
    inner = over(inner, iris, enabled[0]);
    inner = over(inner, texture2D(layers[1], g / (vec2(1.72, 1.4) * pupilScale) + 0.5), enabled[1]);
    float lid = p.y - 0.64 * arch;
    inner *= 1.0 - clamp((-lid / (2.0 * motion.w) - 0.015) * 5.2, 0.0, 0.73);
    vec2 shine = (g + vec2(0.079, 0.096)) / vec2(0.026, 0.031);
    inner += enabled[2] * clamp((1.0 - dot(shine, shine)) * 2.0, 0.0, 1.0) * vec3(1.3, 1.56, 1.9);
    vec4 highlights = texture2D(layers[2], g + vec2(0.442, 0.496));
    inner = over(inner, highlights, enabled[2] * clamp(1.0 - 4.0 * g.y, 0.18, 1.0));

    vec3 color = mix(skin, inner, socket.a * smoothstep(0.02, 0.08, opening));
    vec2 shift = (pivot - lids) * (1.0 - opening);
    vec4 lower = texture2D(layers[5], place(p - vec2(0.0, 0.48 * arch + shift.y), 5));
    color = over(color, lower, enabled[5] * smoothstep(0.02, 0.3, opening));
    color = over(color, texture2D(layers[4], place(vec2(p.x, lid - shift.x), 4)), enabled[4]);
    vec2 brow = vec2(0.77 * p.x, p.y + 0.092 * motion.w + pose.w * 0.05);
    return over(color, texture2D(layers[6], place(brow, 6)), enabled[6]);
}
