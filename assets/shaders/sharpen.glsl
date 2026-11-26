// ArkVid unsharp mask, from ArkImage's filter: a separable Gaussian blur
// (radius ceil(2.5 sigma)), then out = in + amount * (in - blur) where the
// difference is above the threshold.

//!PARAM amount
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 4.0
0.0

//!PARAM sigma
//!TYPE float
//!MINIMUM 0.3
//!MAXIMUM 3.0
1.0

//!PARAM threshold
//!TYPE float
//!MINIMUM 0.0
//!MAXIMUM 0.25
0.0

//!HOOK OUTPUT
//!BIND HOOKED
//!SAVE ARKBLURH
//!DESC ArkVid sharpen (blur x)
//!WHEN amount 0 >

vec4 hook() {
    int r = int(min(ceil(2.5 * sigma), 8.0));
    vec4 acc = vec4(0.0);
    float wsum = 0.0;
    for (int i = -8; i <= 8; i++) {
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
    int r = int(min(ceil(2.5 * sigma), 8.0));
    vec4 acc = vec4(0.0);
    float wsum = 0.0;
    for (int i = -8; i <= 8; i++) {
        if (i < -r || i > r) continue;
        float w = exp(-float(i * i) / (2.0 * sigma * sigma));
        acc += w * ARKBLURH_tex(ARKBLURH_pos + vec2(0.0, float(i)) * ARKBLURH_pt);
        wsum += w;
    }
    vec4 blur = acc / wsum;
    vec4 c = HOOKED_tex(HOOKED_pos);
    vec3 d = c.rgb - blur.rgb;
    vec3 keep = step(vec3(threshold), abs(d));
    return vec4(clamp(c.rgb + amount * d * keep, 0.0, 1.0), c.a);
}
