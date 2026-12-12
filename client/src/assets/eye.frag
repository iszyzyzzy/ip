// 与 eyes/assets/eyes.wgsl 共用七层画稿。单屏直接显示上报姿态，不叠加弹性形变。
varying vec2 screenUV;
uniform sampler2D layers[7];
uniform vec4 placement[7]; // 偏移、缩放、视线系数
uniform float enabled[7];
uniform vec4 motion; // 视线范围、闭眼中心、画布半径
uniform vec2 lids;
uniform vec4 pose; // 视线、开合、眉毛
uniform vec3 backdrop, tint;
uniform float side, roll, tilt, fit, irisScale, pupilScale;
uniform int expression;

vec2 place(vec2 p, int i) {
    return (p / (2.0 * motion.w) - placement[i].xy) / placement[i].z + 0.5;
}

// 虹膜、高光朝向光源，不随左右眼眶镜像。
vec2 gazeUV(vec2 p, int i, vec2 gaze, float scale) {
    vec2 offset = place(p - gaze * placement[i].w, i) - 0.5;
    return offset * vec2(side, 1.0) / scale + 0.5;
}

vec3 over(vec3 base, vec4 paint, float opacity) {
    return mix(base, paint.rgb, paint.a * opacity);
}

float symbol(vec2 uv) {
    // sclera.png 中 alpha >= 0.5 的眼眶边界（512 像素画布）。
    vec2 local = (uv * 512.0 - vec2(260.5, 268.0)) / vec2(281.0, 210.0);
    float d;
    if (expression == 1) {
        vec2 p = local * vec2(0.54, 0.21) + vec2(0.0, -0.013);
        float x = clamp(p.x, -0.24, 0.24);
        d = length(p - vec2(x, -0.085 + 2.5 * x * x));
    } else {
        vec2 p = vec2(local.x * 0.44 + 0.19, abs(local.y * 0.38));
        vec2 line = vec2(0.38, 0.16);
        d = length(p - line * clamp(dot(p, line) / dot(line, line), 0.0, 1.0));
    }
    float aa = max(0.003, fwidth(d) * 0.5);
    return 1.0 - smoothstep(0.031 - aa, 0.031 + aa, d);
}

void main() {
    vec2 p = (screenUV - 0.5) / fit;
    p = mat2(cos(roll), -sin(roll), sin(roll), cos(roll)) * p;
    p.x *= side;
    p.y += p.x * tilt;
    vec2 gaze = pose.xy * vec2(side, 1.0) * motion.xy;

    if (expression != 0) {
        float light = dot(backdrop, vec3(0.2126, 0.7152, 0.0722));
        vec3 ink = light > 0.3 ? vec3(0.09, 0.045, 0.13) : vec3(0.94, 0.89, 0.98);
        gl_FragColor = vec4(mix(backdrop, ink, symbol(place(p - gaze * placement[0].w, 3))), 1.0);
        return;
    }

    float opening = clamp(pose.z, 0.0, 1.4);
    float pivot = motion.z;
    vec2 q = vec2(p.x, pivot + (p.y - pivot) / max(opening, 0.02));
    vec4 socket = texture2D(layers[3], place(q, 3));
    vec3 inner = over(backdrop, socket, enabled[3]);
    vec4 iris = texture2D(layers[0], gazeUV(q, 0, gaze, irisScale));
    inner = over(inner, iris * vec4(tint, 1.0), enabled[0]);
    inner = over(inner, texture2D(layers[1], gazeUV(q, 1, gaze, irisScale * pupilScale)), enabled[1]);
    inner = over(inner, texture2D(layers[2], gazeUV(q, 2, gaze, irisScale)), enabled[2]);

    // 即使关掉眼白，眼眶仍要裁切瞳孔和高光。
    vec3 color = mix(backdrop, inner, socket.a * smoothstep(0.02, 0.08, opening));
    vec2 shift = (pivot - lids) * (1.0 - opening);
    vec4 lower = texture2D(layers[5], place(p - vec2(0.0, shift.y), 5));
    color = over(color, lower, enabled[5] * smoothstep(0.02, 0.3, opening));
    color = over(color, texture2D(layers[4], place(p - vec2(0.0, shift.x), 4)), enabled[4]);
    color = over(color, texture2D(layers[6], place(p + vec2(0.0, pose.w * 0.05), 6)), enabled[6]);
    gl_FragColor = vec4(color, 1.0);
}
