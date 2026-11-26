// ArkVid FSR 1 EASU enlarge, ported from ArkImage's gpu.rs (mode 18).
// Runs only when the picture is enlarged; shrinking falls back to mpv's scaler.

//!HOOK MAIN
//!BIND HOOKED
//!WIDTH OUTPUT.w
//!HEIGHT OUTPUT.h
//!WHEN OUTPUT.w HOOKED.w > OUTPUT.h HOOKED.h > *
//!DESC ArkVid EASU

vec4 px(int x, int y) {
    ivec2 d = ivec2(HOOKED_size);
    ivec2 q = clamp(ivec2(x, y), ivec2(0), d - 1);
    return HOOKED_tex((vec2(q) + 0.5) * HOOKED_pt);
}
float luma(vec4 p) { return 0.5 * p.b + p.g + 0.5 * p.r; }
vec3 eset(float w, float a, float b, float c, float d, float e) {
    float lx0 = max(abs(d - c), abs(c - b));
    float dx = d - b;
    float lx = lx0 > 0.0 ? clamp(abs(dx) / lx0, 0.0, 1.0) : 0.0;
    float ly0 = max(abs(e - c), abs(c - a));
    float dy = e - a;
    float ly = ly0 > 0.0 ? clamp(abs(dy) / ly0, 0.0, 1.0) : 0.0;
    return vec3(dx * w, dy * w, (lx * lx + ly * ly) * w);
}

vec4 hook() {
    vec2 sp = HOOKED_pos * HOOKED_size - 0.5;
    vec2 fl = floor(sp);
    float x = sp.x - fl.x;
    float y = sp.y - fl.y;
    int ix = int(fl.x);
    int iy = int(fl.y);
    ivec2 offs[12] = ivec2[12](ivec2(0, -1), ivec2(1, -1), ivec2(-1, 0), ivec2(0, 0), ivec2(1, 0), ivec2(2, 0),
                               ivec2(-1, 1), ivec2(0, 1), ivec2(1, 1), ivec2(2, 1), ivec2(0, 2), ivec2(1, 2));
    vec4 t[12];
    float l[12];
    for (int k = 0; k < 12; k++) {
        t[k] = px(ix + offs[k].x, iy + offs[k].y);
        l[k] = luma(t[k]);
    }
    vec3 s = eset((1.0 - x) * (1.0 - y), l[0], l[2], l[3], l[4], l[7])
           + eset(x * (1.0 - y), l[1], l[3], l[4], l[5], l[8])
           + eset((1.0 - x) * y, l[3], l[6], l[7], l[8], l[10])
           + eset(x * y, l[4], l[7], l[8], l[9], l[11]);
    float dr = s.x * s.x + s.y * s.y;
    float dx = 1.0;
    float dy = 0.0;
    if (dr >= 1.0 / 32768.0) { dx = s.x / sqrt(dr); dy = s.y / sqrt(dr); }
    float len = (s.z * 0.5) * (s.z * 0.5);
    float stretch = (dx * dx + dy * dy) / max(abs(dx), abs(dy));
    vec2 l2 = vec2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    float lob = 0.5 + (1.0 / 4.0 - 0.04 - 0.5) * len;
    float clp = 1.0 / lob;
    vec4 ac = vec4(0.0);
    float aw = 0.0;
    for (int k = 0; k < 12; k++) {
        vec2 off = vec2(float(offs[k].x) - x, float(offs[k].y) - y);
        float vx = (off.x * dx + off.y * dy) * l2.x;
        float vy = (off.x * -dy + off.y * dx) * l2.y;
        float d2 = min(vx * vx + vy * vy, clp);
        float wb0 = 2.0 / 5.0 * d2 - 1.0;
        float wa = lob * d2 - 1.0;
        float wb = 25.0 / 16.0 * wb0 * wb0 - (25.0 / 16.0 - 1.0);
        float w = wb * wa * wa;
        ac += t[k] * w;
        aw += w;
    }
    vec4 mn = min(min(t[3], t[4]), min(t[7], t[8]));
    vec4 mx = max(max(t[3], t[4]), max(t[7], t[8]));
    return aw != 0.0 ? clamp(ac / aw, mn, mx) : t[3];
}
