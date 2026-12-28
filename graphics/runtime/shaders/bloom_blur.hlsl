// The engine's bloom blur (ps#b73c3be3, 4 draws of the quarter-size pass) for a scene drawn smaller than the screen.
//
// The engine's vertex shaders place the four taps on a line through the pixel, at -2.247664, -0.444672, 1.339244 and 3.0
// steps of a number of TEXELS. A smaller scene has larger texels, so the same blur would reach further across the screen.
// Here the taps move towards the pixel by SCALE = scene size / screen size, which gives the reach of a full-size scene.
// Weights, gain, input signature (TEXCOORD0..3), t0/s0 slot and cb0 layout are the engine's.
//
// SCALE is prepended as a #define by bloomblur::source.

cbuffer cb0 : register(b0)
{
    float4 gain; // .w
};

Texture2D t0 : register(t0);
SamplerState s0 : register(s0);

struct BlurIn
{
    float2 p0 : TEXCOORD0; // v0.xy
    float2 p1 : TEXCOORD1; // v0.zw
    float2 p2 : TEXCOORD2; // v1.xy
    float2 p3 : TEXCOORD3; // v1.zw
};

float4 bloom_blur(BlurIn i) : SV_Target
{
    float2 centre = i.p3 - (i.p3 - i.p0) * (3.0 / 5.247664);
    float4 r = t0.Sample(s0, lerp(centre, i.p1, SCALE)) * 0.487427;
    r = t0.Sample(s0, lerp(centre, i.p0, SCALE)) * 0.147914 + r;
    r = t0.Sample(s0, lerp(centre, i.p2, SCALE)) * 0.328026 + r;
    r = t0.Sample(s0, lerp(centre, i.p3, SCALE)) * 0.036633 + r;
    return float4(r.xyz * gain.w, r.w);
}
