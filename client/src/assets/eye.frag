varying vec2 screenUV;
uniform vec4 pose;
uniform float side;

// 虹膜、高光朝向光源，不随左右眼眶镜像。
vec2 gazeUV(vec2 p, int i, vec2 gaze, float scale) {
    vec2 offset = place(p - gaze * placement[i].w, i) - 0.5;
    return offset * vec2(side, 1.0) / scale + 0.5;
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
