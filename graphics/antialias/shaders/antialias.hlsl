// What NVIDIA's library gets besides the picture, and the write-back (src/scene.rs). Full-screen triangles; every texture is read with Load.

Texture2D<float4> t_color : register(t10);  // the result (ps_store)
Texture2D<float> t_depth : register(t11);   // the engine's depth buffer
Buffer<float4> t_cur : register(t12);       // view-projection rows of this frame
Buffer<float4> t_prev : register(t13);      // view-projection rows of the last frame

cbuffer C : register(b0) {
    float2 size;      // scene size in pixels
    float2 jitter;    // how far this frame's picture was moved, in pixels (y down)
    float have_prev;  // 0: no last frame, the vectors are zero
    float3 pad;
};

float4 vs_main(uint i : SV_VertexID) : SV_Position {
    return float4(i == 2 ? 3 : -1, i == 1 ? 3 : -1, 0, 1);
}

// The engine's depth. The last column or row of a picture moved left or up was not drawn (src/edges.rs): its neighbour counts.
float scene_depth(float2 p) {
    return t_depth.Load(int3(min(p, size - 1 - (float2)(jitter < 0)), 0));
}

struct Vectors {
    float2 motion : SV_Target0;
    float depth : SV_Target1;
};

// Camera motion, in pixels, from this frame's position to the last frame's, of the point at depth d. The last clip
// position is computed as this one plus (last - current matrix) * world position: world positions are large (thousands of units) and
// the matrices nearly equal, so the direct product would lose the small difference that is the answer. A still camera gives exactly zero.
float2 camera_motion(float4 pos, float d) {
    float4 x = t_cur[0], y = t_cur[1], z = t_cur[2], w = t_cur[3];
    // The depth row is a combination of the w row: ndc_z = a + b / clip_w.
    float a = dot(z.xyz, w.xyz) / dot(w.xyz, w.xyz);
    float b = z.w - a * w.w;
    float e = d - a;
    float cw = b / (b < 0 ? min(e, -1e-9) : max(e, 1e-9));

    float2 p = pos.xy - jitter;
    float2 ndc = float2(p.x / size.x * 2 - 1, 1 - p.y / size.y * 2);
    // World position: the three rows x, y, w times P give (ndc * cw, cw) minus the translations.
    float3 r = float3(ndc * cw, cw) - float3(x.w, y.w, w.w);
    float3 c0 = cross(y.xyz, w.xyz), c1 = cross(w.xyz, x.xyz), c2 = cross(x.xyz, y.xyz);
    float4 world = float4((c0 * r.x + c1 * r.y + c2 * r.z) / dot(x.xyz, c0), 1);

    float dx = dot(t_prev[0] - x, world), dy = dot(t_prev[1] - y, world), dw = dot(t_prev[3] - w, world);
    float pw = cw + dw;
    if (pw <= 1e-4) return 0;  // behind the last camera: nothing to point at
    float2 moved = (float2(dx, dy) - ndc * dw) / pw;
    return moved * float2(0.5, -0.5) * size;
}

Vectors ps_vectors(float4 pos : SV_Position) {
    Vectors o;
    o.depth = scene_depth(pos.xy);
    o.motion = have_prev < 0.5 ? 0 : camera_motion(pos, o.depth);
    return o;
}

// A mesh with a skeleton, drawn by the twin of its own shader (src/vstwin.rs): where the point is and where it was.
struct Object {
    float4 pos : SV_Position;
    float4 now : TEXCOORD0;
    float4 last : TEXCOORD1;
};

static const float SAME_DEPTH = 1e-5;  // 168 steps of the depth buffer: the same surface as the scene's pixel
static const float MAX_OWN = 0.08;     // of the picture's height, in a frame: farther than that is another object, not a step

float2 ps_object(Object i) : SV_Target {
    float d = scene_depth(i.pos.xy);
    if (abs(d - i.pos.z) > SAME_DEPTH || i.last.w <= 1e-4) discard;
    float2 motion = (i.last.xy / i.last.w - i.now.xy / i.now.w) * float2(0.5, -0.5) * size;
    if (!(distance(motion, camera_motion(i.pos, d)) <= MAX_OWN * size.y)) discard;
    return motion;
}


// The result over what the engine drew: the scene's target or the screen's (the blend state writes RGB only: alpha is the engine's material mask).
float4 ps_store(float4 pos : SV_Position) : SV_Target {
    float3 c = t_color.Load(int3(pos.xy, 0)).rgb;
    return float4(c, 1);
}
