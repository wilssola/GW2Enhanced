// The passes of a float scene (src/float_scene.rs), after antialias.hlsl. The scene is square-root encoded (the engine's own r*r
// decode); NVIDIA's library gets linear light.

float4 ps_linear(float4 pos : SV_Position) : SV_Target {
    float3 c = t_color.Load(int3(pos.xy, 0)).rgb;
    return float4(c * abs(c), 1);
}

float4 ps_encode(float4 pos : SV_Position) : SV_Target {
    return float4(sqrt(max(t_color.Load(int3(pos.xy, 0)).rgb, 0)), 1);
}
