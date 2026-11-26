// ArkVid Scale2x and Eagle, ported from ArkImage's gpu.rs (modes 20 and 21).
// ArkVid writes this file with MODE set to 20 (Scale2x) or 21 (Eagle).

//!HOOK MAIN
//!BIND HOOKED
//!WIDTH OUTPUT.w
//!HEIGHT OUTPUT.h
//!WHEN OUTPUT.w HOOKED.w > OUTPUT.h HOOKED.h > *
//!DESC ArkVid pixel-art enlarge

#define MODE 20

vec4 px(int x, int y) {
    ivec2 d = ivec2(HOOKED_size);
    ivec2 q = clamp(ivec2(x, y), ivec2(0), d - 1);
    return HOOKED_tex((vec2(q) + 0.5) * HOOKED_pt);
}
bool same(vec4 a, vec4 b) {
    vec4 d = abs(a - b);
    return d.r + d.g + d.b + d.a <= 0.1;
}

vec4 hook() {
    vec2 sp = HOOKED_pos * HOOKED_size;
    vec2 fl = floor(sp);
    vec2 fr = sp - fl;
    int ix = int(fl.x);
    int iy = int(fl.y);
    bool left = fr.x < 0.5;
    bool top = fr.y < 0.5;
    vec4 a = px(ix - 1, iy - 1), b = px(ix, iy - 1), c = px(ix + 1, iy - 1);
    vec4 d = px(ix - 1, iy), e = px(ix, iy), f = px(ix + 1, iy);
    vec4 g = px(ix - 1, iy + 1), h = px(ix, iy + 1), i = px(ix + 1, iy + 1);
    vec4 o = e;
#if MODE == 21
    if (top && left && same(a, b) && same(b, d)) o = a;
    if (top && !left && same(b, c) && same(c, f)) o = c;
    if (!top && left && same(d, g) && same(g, h)) o = g;
    if (!top && !left && same(f, i) && same(i, h)) o = i;
#else
    if (top && left && same(b, d) && !same(b, f) && !same(d, h)) o = d;
    if (top && !left && same(b, f) && !same(b, d) && !same(f, h)) o = f;
    if (!top && left && same(d, h) && !same(d, b) && !same(h, f)) o = d;
    if (!top && !left && same(h, f) && !same(d, h) && !same(b, f)) o = f;
#endif
    return o;
}
