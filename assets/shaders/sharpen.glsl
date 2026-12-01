// ArkVid unsharp mask, from ArkImage's filter: a separable Gaussian blur
// (radius ceil(2.5 sigma)), then out = in + amount * gain * (in - blur). The gain
// is soft: 0 at the threshold, full at twice it. Grain smoothing then runs an
// edge-aware 3x3 average (ArkImage's render::smooth_grain).

//!PARAM amount
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 4.0
0.0

//!PARAM sigma
//!TYPE float
//!MINIMUM 0.25
//!MAXIMUM 4.0
1.0

//!PARAM threshold
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 0.25
0.0

//!PARAM grain
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 100.0
0.0

//!HOOK OUTPUT
//!BIND HOOKED
//!SAVE ARKBLURH
//!DESC ArkVid sharpen (blur x)
//!WHEN amount 0 >

vec4 hook() {
    int r = int(min(ceil(2.5 * sigma), 10.0));
    vec4 acc = vec4(0.0);
    float wsum = 0.0;
    for (int i = -10; i <= 10; i++) {
        if (i < -r || i > r) continue;
        float w = exp(-float(i * i) / (2.0 * sigma * sigma));
        acc += w * HOOKED_tex(HOOKED_pos + vec2(float(i), 0.0) * HOOKED_pt);
        wsum += w;
    }
    return acc / wsum;
}

//!HOOK OUTPUT
//!BIND HOOKED
//!BIND ARKBLURH
//!DESC ArkVid sharpen (blur y, mask)
//!WHEN amount 0 >

vec4 hook() {
    int r = int(min(ceil(2.5 * sigma), 10.0));
    vec4 acc = vec4(0.0);
    float wsum = 0.0;
    for (int i = -10; i <= 10; i++) {
        if (i < -r || i > r) continue;
        float w = exp(-float(i * i) / (2.0 * sigma * sigma));
        acc += w * ARKBLURH_tex(ARKBLURH_pos + vec2(0.0, float(i)) * ARKBLURH_pt);
        wsum += w;
    }
    vec4 blur = acc / wsum;
    vec4 c = HOOKED_tex(HOOKED_pos);
    vec3 d = c.rgb - blur.rgb;
    vec3 g = vec3(1.0);
    if (threshold > 0.0)
        g = smoothstep(0.0, 1.0, clamp((abs(d) - threshold) / threshold, 0.0, 1.0));
    return vec4(clamp(c.rgb + amount * g * d, 0.0, 1.0), c.a);
}

//!HOOK OUTPUT
//!BIND HOOKED
//!DESC ArkVid grain smoothing
//!WHEN grain 0 >

vec4 hook() {
    // ArkImage weighs 0-255 differences by exp(-d2 / (2 g^2)); here colours are 0-1
    float k = 65025.0 / (2.0 * grain * grain);
    vec4 c0 = HOOKED_tex(HOOKED_pos);
    vec3 acc = vec3(0.0);
    float ws = 0.0;
    for (int dy = -1; dy <= 1; dy++) {
        for (int dx = -1; dx <= 1; dx++) {
            vec3 q = HOOKED_tex(HOOKED_pos + vec2(float(dx), float(dy)) * HOOKED_pt).rgb;
            vec3 e = q - c0.rgb;
            int m = abs(dx) + abs(dy);
            float sp = m == 0 ? 1.0 : (m == 1 ? 0.6 : 0.35);
            float w = sp * exp(-dot(e, e) * k);
            acc += w * q;
            ws += w;
        }
    }
    return vec4(acc / ws, c0.a);
}
