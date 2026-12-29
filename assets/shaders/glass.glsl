// ArkVid's glass behind the control bar. Lens after rust-glass
// (github.com/MasterKPG/rust-glass, MIT, (c) 2026 Mohammad Amara; notice in THIRD-PARTY.md).
// The metrics are the user's (2026-12-30): no outline, rim or shadow. Sizes are px at 100%
// scale, times glass_s. Positions are output pixels, from the top left of the picture.

//!PARAM glass_a
//!DESC opacity; 0 skips all the work
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 1.0
0.0

//!PARAM glass_x0
//!TYPE float
0.0

//!PARAM glass_y0
//!TYPE float
0.0

//!PARAM glass_x1
//!TYPE float
0.0

//!PARAM glass_y1
//!TYPE float
0.0

//!PARAM glass_s
//!DESC the interface's scale
//!TYPE float
1.0

//!HOOK OUTPUT
//!BIND HOOKED
//!SAVE GLASS1
//!WIDTH HOOKED.w 4 /
//!HEIGHT HOOKED.h 4 /
//!DESC ArkVid glass: quarter size

vec4 hook() {
    float y = HOOKED_pos.y * HOOKED_size.y, m = 60.0 * glass_s;
    if (glass_a <= 0.0 || y < glass_y0 - m || y > glass_y1 + m) return vec4(0.0);
    vec4 c = HOOKED_texOff(vec2(-1.0, -1.0)) + HOOKED_texOff(vec2(1.0, -1.0))
           + HOOKED_texOff(vec2(-1.0, 1.0)) + HOOKED_texOff(vec2(1.0, 1.0));
    return c * 0.25;
}

//!HOOK OUTPUT
//!BIND HOOKED
//!BIND GLASS1
//!SAVE GLASS2
//!WIDTH HOOKED.w 4 /
//!HEIGHT HOOKED.h 4 /
//!DESC ArkVid glass: blur across

// Three 32 px box passes in one: their combined weight at u box widths from the middle.
float box3(float u) {
    u = abs(u);
    return u < 0.5 ? 0.75 - u * u : 0.5 * pow(max(1.5 - u, 0.0), 2.0);
}

vec4 hook() {
    float y = GLASS1_pos.y * HOOKED_size.y, m = 56.0 * glass_s;
    if (glass_a <= 0.0 || y < glass_y0 - m || y > glass_y1 + m) return vec4(0.0);
    float box = 8.0 * glass_s;
    int n = int(ceil(1.5 * box));
    vec4 c = vec4(0.0);
    float w = 0.0;
    for (int i = -n; i <= n; i++) {
        float k = box3(float(i) / box);
        float x = clamp(GLASS1_pos.x + float(i) * GLASS1_pt.x, 0.5 * GLASS1_pt.x, 1.0 - 0.5 * GLASS1_pt.x);
        c += k * GLASS1_tex(vec2(x, GLASS1_pos.y));
        w += k;
    }
    return c / w;
}

//!HOOK OUTPUT
//!BIND HOOKED
//!BIND GLASS2
//!SAVE GLASS3
//!WIDTH HOOKED.w 4 /
//!HEIGHT HOOKED.h 4 /
//!DESC ArkVid glass: blur down

float box3(float u) {
    u = abs(u);
    return u < 0.5 ? 0.75 - u * u : 0.5 * pow(max(1.5 - u, 0.0), 2.0);
}

vec4 hook() {
    float y = GLASS2_pos.y * HOOKED_size.y;
    if (glass_a <= 0.0 || y < glass_y0 - 6.0 || y > glass_y1 + 6.0) return vec4(0.0);
    float box = 8.0 * glass_s;
    int n = int(ceil(1.5 * box));
    vec4 c = vec4(0.0);
    float w = 0.0;
    for (int i = -n; i <= n; i++) {
        float k = box3(float(i) / box);
        float v = clamp(GLASS2_pos.y + float(i) * GLASS2_pt.y, 0.5 * GLASS2_pt.y, 1.0 - 0.5 * GLASS2_pt.y);
        c += k * GLASS2_tex(vec2(GLASS2_pos.x, v));
        w += k;
    }
    return c / w;
}

//!HOOK OUTPUT
//!BIND HOOKED
//!BIND GLASS3
//!DESC ArkVid glass

const float RADIUS = 8.0;     // corner radius
const float EDGE = 16.0;      // curved edge width, in from the outline
const float BEND = 32.0;      // bend at the outline, 0 where the curve ends
const float SPLIT = 0.25;     // red bends 25% more, blue 25% less
const float SOFT_MID = 0.75;  // middle: 75% blurred, 25% sharp
const float SOFT_RIM = 0.25;  // very edge: 25% blurred, 75% sharp
const vec3 TINT = vec3(16.0 / 255.0);  // #101010
const float TINT_A = 0.66;

vec3 sharp_at(vec2 p) {
    return HOOKED_tex(clamp(p, vec2(0.5), HOOKED_size - 0.5) / HOOKED_size).rgb;
}

// quarter circle: BEND at the outline, falling steeply to 0 at EDGE
float bend(float depth) {
    float u = 1.0 - clamp(depth / (EDGE * glass_s), 0.0, 1.0);
    return BEND * glass_s * (1.0 - sqrt(max(1.0 - u * u, 0.0)));
}

vec4 hook() {
    vec4 src = HOOKED_tex(HOOKED_pos);
    if (glass_a <= 0.0) return src;
    vec2 p = HOOKED_pos * HOOKED_size;

    // distance to the outline (negative inside) and outward direction
    vec2 h = 0.5 * vec2(glass_x1 - glass_x0, glass_y1 - glass_y0);
    float r = min(RADIUS * glass_s, min(h.x, h.y));
    vec2 c = p - (vec2(glass_x0, glass_y0) + h);
    vec2 s = vec2(c.x >= 0.0 ? 1.0 : -1.0, c.y >= 0.0 ? 1.0 : -1.0);
    vec2 q = abs(c) - (h - r);
    float d = q.y - r;
    vec2 n = vec2(0.0, s.y);
    if (q.x > 0.0 && q.y > 0.0) {
        d = length(q) - r;
        n = s * normalize(q);
    } else if (q.x > q.y) {
        d = q.x - r;
        n = vec2(s.x, 0.0);
    }
    if (d >= 0.5) return src;
    float depth = max(-d, 0.0);

    // bent sharp picture: 16 steps, each weighted towards its own colour
    vec3 lens = src.rgb;
    if (depth < EDGE * glass_s) {
        vec3 sum = vec3(0.0), ws = vec3(0.0);
        for (int i = 0; i < 16; i++) {
            float t = (float(i) + 0.5) / 16.0;
            float j = (float((i * 5 + 2) % 16) + 0.5) / 16.0 - 0.5;
            vec3 w = max(vec3(1.0) - abs(vec3(t) - vec3(0.0, 0.5, 1.0)) * 1.9, vec3(0.0));
            float k = bend(max(depth + j, 0.0)) * (1.0 + SPLIT * (1.0 - 2.0 * t)) + j;
            sum += sharp_at(p - n * k) * w;
            ws += w;
        }
        lens = sum / ws;
    }

    // blur over it, clearer at the rim, then the tint
    vec3 haze = GLASS3_tex(HOOKED_pos).rgb;
    vec3 glass = mix(lens, haze, mix(SOFT_RIM, SOFT_MID, smoothstep(0.0, EDGE * glass_s, depth)));
    vec3 tinted = mix(glass, TINT, TINT_A);

    // the untouched picture outside the outline, with a smooth edge
    return vec4(mix(src.rgb, tinted, clamp(0.5 - d, 0.0, 1.0) * glass_a), src.a);
}
