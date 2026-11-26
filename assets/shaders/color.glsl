// ArkVid colour correction: temperature and a three-band tone curve.
// Brightness, contrast, saturation and gamma use mpv's own controls.
// Runs on OUTPUT, so it acts on the picture after tone mapping.

//!PARAM temperature
//!DESC warm (+) or cool (-)
//!TYPE float
//!MINIMUM -1.0
//!MAXIMUM 1.0
0.0

//!PARAM shadows
//!TYPE float
//!MINIMUM -1.0
//!MAXIMUM 1.0
0.0

//!PARAM mids
//!TYPE float
//!MINIMUM -1.0
//!MAXIMUM 1.0
0.0

//!PARAM highlights
//!TYPE float
//!MINIMUM -1.0
//!MAXIMUM 1.0
0.0

//!HOOK OUTPUT
//!BIND HOOKED
//!DESC ArkVid colour correction

vec3 curve(vec3 x) {
    // Band weights sum to 1; x(1-x) keeps black and white fixed.
    vec3 ws = (1.0 - x) * (1.0 - x);
    vec3 wm = 2.0 * x * (1.0 - x);
    vec3 wh = x * x;
    vec3 band = shadows * ws + mids * wm + highlights * wh;
    return x + band * x * (1.0 - x) * 1.6;
}

vec4 hook() {
    vec4 c = HOOKED_tex(HOOKED_pos);
    vec3 rgb = clamp(c.rgb, 0.0, 1.0);
    rgb *= vec3(1.0 + 0.18 * temperature, 1.0 + 0.02 * temperature, 1.0 - 0.18 * temperature);
    rgb = curve(clamp(rgb, 0.0, 1.0));
    return vec4(clamp(rgb, 0.0, 1.0), c.a);
}
