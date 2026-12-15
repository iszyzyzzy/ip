// 与 eyes/assets/eyes.wgsl 共用七层画稿。单屏直接显示上报姿态，不叠加弹性形变。
uniform sampler2D layers[7];
uniform vec4 placement[7]; // 偏移、缩放、视线系数
uniform float enabled[7];
uniform vec4 motion; // 视线范围、闭眼中心、画布半径
uniform vec2 lids;
uniform vec3 backdrop, tint;
uniform float roll, tilt, fit, irisScale, pupilScale;
uniform int expression;

vec2 place(vec2 p, int i) {
    return (p / (2.0 * motion.w) - placement[i].xy) / placement[i].z + 0.5;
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
