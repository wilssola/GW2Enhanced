//! The twin of a vertex shader, for the motion vectors of what moves by itself (`objects.rs`).
//!
//! The engine moves things in the vertex shader: the bones of a character or the place of an object are in constant buffer 0. The twin runs the engine's own code
//! twice, on the constants of this frame (`b0`) and on those of the last (`b1`), and hands both clip positions to the pixel shader:
//! `SV_Position` and `TEXCOORD0` (now), `TEXCOORD1` (then). Nothing else of the shader is known or needed.
//!
//! It is the token stream that is rewritten (plain data in, plain data out: host-tested). Temporaries, arrays and outputs of the second run
//! get registers of their own; what the shader wrote to its outputs goes to temporaries, and only the positions are kept. Both runs read
//! the same textures (wind and wave patterns: only the constants move them). A shader with anything this does not know (buffers other than
//! the constants, calls, an early return, another constant buffer) has no twin.

use crate::dxbc::{OP_CUSTOMDATA, OP_DCL_TEMPS, OP_MOV, OP_RET, OP_RETC, T_IMM32, T_IMM64, T_OUTPUT, T_TEMP, dst, is_decl, op_len, outputs, rd32, seal, shader_chunk, src_temp};

const OP_CALL: u32 = 0x04;
const OP_CALLC: u32 = 0x05;
const OP_LABEL: u32 = 0x2C;
const OP_DCL_RESOURCE: u32 = 0x58;
const OP_DCL_CONSTANT_BUFFER: u32 = 0x59;
const OP_DCL_SAMPLER: u32 = 0x5A;
const OP_DCL_INPUT: u32 = 0x5F;
const OP_DCL_INPUT_SGV: u32 = 0x60;
const OP_DCL_OUTPUT: u32 = 0x65;
const OP_DCL_OUTPUT_SIV: u32 = 0x67;
const OP_DCL_INDEXABLE_TEMP: u32 = 0x69;
const OP_DCL_GLOBAL_FLAGS: u32 = 0x6A;
const T_INDEXABLE_TEMP: u32 = 3;
const T_CONSTANT_BUFFER: u32 = 8;
/// Set in the declaration of a constant buffer that is indexed by a register.
const DYNAMIC_INDEXED: u32 = 1 << 11;
/// Kind of a declared resource that is a buffer: it may hold bones, of which only this frame's are there.
const BUFFER: u32 = 1;
/// Texture and sampler slots a twin can use (`objects.rs` keeps what is bound to them).
pub const TEXTURE_SLOTS: usize = 8;
const POSITION: u32 = 1;
const VERTEX_SHADER: u32 = 1;
/// Constants (16 bytes each) from which a dynamically indexed buffer 0 is taken for a skeleton: the engine's have 1024 and more.
const SKELETON_ROWS: u32 = 256;
/// The camera (four rows) and a place (three).
const PLACED_ROWS: u32 = 7;

/// What the rewritten code has instead of the registers of the original.
#[derive(Clone, Copy)]
struct Run {
    /// First temporary of this run.
    temps: u32,
    /// First array of temporaries of this run.
    arrays: u32,
    /// First of the temporaries that take the outputs.
    outputs: u32,
    /// The constant buffer it reads.
    cb: u32,
}

fn tokens(code: &[u8]) -> Option<(Vec<u32>, bool)> {
    let (_, off, size) = shader_chunk(code)?;
    let t: Vec<u32> = code[off + 8..off + 8 + size].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let total = *t.get(1)? as usize;
    if t[0] >> 16 != VERTEX_SHADER || total > t.len() || total < 2 {
        return None;
    }
    let mut t = t;
    t.truncate(total);
    Some((t, &code[off..off + 4] == b"SHEX"))
}

/// How a vertex shader places what it draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Moves {
    /// With a skeleton: buffer 0 is large and indexed by a register.
    Bones,
    /// With the constants of buffer 0, the same for every vertex.
    Whole,
}

/// None: buffer 0 cannot hold the camera and a place.
pub fn moves(code: &[u8]) -> Option<Moves> {
    let (t, _) = tokens(code)?;
    let mut p = 2;
    while let Some(len) = op_len(&t, p) {
        let op = t[p] & 0x7FF;
        if op != OP_CUSTOMDATA && !is_decl(op) {
            return None;
        }
        if op == OP_DCL_CONSTANT_BUFFER && t.get(p + 2) == Some(&0) {
            let rows = *t.get(p + 3)?;
            return match t[p] & DYNAMIC_INDEXED != 0 {
                true => (rows >= SKELETON_ROWS).then_some(Moves::Bones),
                false => (rows >= PLACED_ROWS).then_some(Moves::Whole),
            };
        }
        p += len;
    }
    None
}

/// Rewrites the operand at `p` for `run`; returns the position after it.
fn operand(t: &mut [u32], mut p: usize, run: Run) -> Option<usize> {
    let at = p;
    let tok = *t.get(p)?;
    p += 1;
    let mut ext = tok >> 31 != 0;
    while ext {
        ext = *t.get(p)? >> 31 != 0;
        p += 1;
    }
    let (ty, four) = ((tok >> 12) & 0xFF, tok & 3 == 2);
    match ty {
        T_IMM32 => return Some(p + if four { 4 } else { 1 }),
        T_IMM64 => return Some(p + if four { 8 } else { 2 }),
        _ => {}
    }
    let first_is_plain = (tok >> 22) & 7 == 0;
    let dims = (tok >> 20) & 3;
    match ty {
        T_TEMP if dims == 1 && first_is_plain => *t.get_mut(p)? += run.temps,
        T_INDEXABLE_TEMP if dims == 2 && first_is_plain => *t.get_mut(p)? += run.arrays,
        T_OUTPUT if dims == 1 && first_is_plain => {
            t[at] = (tok & !(0xFF << 12)) | (T_TEMP << 12);
            *t.get_mut(p)? += run.outputs;
        }
        T_CONSTANT_BUFFER if dims == 2 && first_is_plain && *t.get(p)? == 0 => t[p] = run.cb,
        T_TEMP | T_INDEXABLE_TEMP | T_OUTPUT | T_CONSTANT_BUFFER => return None,
        _ => {}
    }
    for d in 0..dims {
        // An index: a number, a number of 64 bits, a register, or a number plus a register.
        p = match (tok >> (22 + 3 * d)) & 7 {
            0 => p + 1,
            1 => p + 2,
            2 => operand(t, p, run)?,
            3 => operand(t, p + 1, run)?,
            _ => return None,
        };
    }
    Some(p)
}

/// Appends the instructions of `body` rewritten for `run`.
fn append(out: &mut Vec<u32>, body: &[u32], run: Run) -> Option<()> {
    let mut t = body.to_vec();
    let mut p = 0;
    while p < t.len() {
        let end = p + op_len(&t, p)?;
        if end > t.len() || matches!(t[p] & 0x7FF, OP_RET | OP_RETC | OP_CALL | OP_CALLC | OP_LABEL) {
            return None;
        }
        if t[p] & 0x7FF != OP_CUSTOMDATA {
            let mut q = p + 1;
            let mut ext = t[p] >> 31 != 0;
            while ext {
                ext = *t.get(q)? >> 31 != 0;
                q += 1;
            }
            while q < end {
                q = operand(&mut t, q, run)?;
            }
            if q != end {
                return None;
            }
        }
        p = end;
    }
    out.extend(t);
    Some(())
}

/// The output signature of a twin: `SV_Position`, `TEXCOORD0`, `TEXCOORD1`, a register each.
fn signature() -> Vec<u8> {
    const NAMES: &[u8] = b"SV_Position\0TEXCOORD\0\0\0\0";
    let names_at = 8 + 3 * 24;
    let mut words = vec![3, 8];
    for (reg, (name, index, system)) in [(0, 0, POSITION), (12, 0, 0), (12, 1, 0)].into_iter().enumerate() {
        words.extend([names_at + name, index, system, 3 /* float */, reg as u32, 0xF]);
    }
    let mut v: Vec<u8> = words.iter().flat_map(|w: &u32| w.to_le_bytes()).collect();
    v.extend_from_slice(NAMES);
    v
}

/// The input signature stays as it is, so the engine's input layout fits the twin.
fn input_signature(code: &[u8]) -> Option<&[u8]> {
    (0..rd32(code, 28)? as usize).take(64).find_map(|i| {
        let off = rd32(code, 32 + 4 * i)? as usize;
        let kind = code.get(off..off.checked_add(4)?)?;
        let size = rd32(code, off + 4)? as usize;
        (kind == b"ISGN" || kind == b"ISG1").then(|| code.get(off..off.checked_add(8 + size)?)).flatten()
    })
}

pub struct Twin {
    pub code: Vec<u8>,
    /// It reads textures: the engine's have to be bound.
    pub textures: bool,
}

/// The twin of a vertex shader, or why there is none.
pub fn twin(code: &[u8]) -> Result<Twin, String> {
    let (t, shex) = tokens(code).ok_or("not a vertex shader")?;
    let elems = outputs(code).ok_or("no output signature")?;
    let position = elems.iter().find(|e| e.system == POSITION).ok_or("no position")?.register;
    let outputs = elems.iter().map(|e| e.register + 1).max().unwrap_or(0);
    if outputs > 32 {
        return Err("unexpected output registers".into());
    }

    let mut decls = Vec::new();
    let mut temps = 0;
    let mut arrays: Vec<[u32; 4]> = Vec::new();
    let mut textures = false;
    let mut p = 2;
    while p < t.len() {
        let len = op_len(&t, p).filter(|l| p + l <= t.len()).ok_or("unexpected layout")?;
        let d = &t[p..p + len];
        match d[0] & 0x7FF {
            OP_DCL_CONSTANT_BUFFER if len == 4 && d[2] == 0 => {
                decls.extend_from_slice(d);
                decls.extend_from_slice(&[d[0], d[1], 1, d[3]]);
            }
            OP_DCL_TEMPS if len == 2 => temps = d[1],
            OP_DCL_INDEXABLE_TEMP if len == 4 => arrays.push([d[0], d[1], d[2], d[3]]),
            OP_DCL_INPUT | OP_DCL_INPUT_SGV | OP_DCL_GLOBAL_FLAGS | OP_CUSTOMDATA => decls.extend_from_slice(d),
            OP_DCL_OUTPUT | OP_DCL_OUTPUT_SIV => {}
            op @ (OP_DCL_RESOURCE | OP_DCL_SAMPLER) if len >= 3 && (d[2] as usize) < TEXTURE_SLOTS && (op == OP_DCL_SAMPLER || (d[0] >> 11) & 0x1F != BUFFER) => {
                decls.extend_from_slice(d);
                textures = true;
            }
            op if is_decl(op) => return Err(format!("a declaration it does not know ({:#010x})", d[0])),
            _ => break,
        }
        p += len;
    }
    let body = match t[p..].split_last() {
        Some((ret, body)) if ret & 0x7FF == OP_RET && ret >> 24 == 1 => body,
        _ => return Err("does not end with a return".into()),
    };

    let arrays_end = arrays.iter().map(|a| a[1] + 1).max().unwrap_or(0);
    let now = Run { temps: 0, arrays: 0, outputs: temps, cb: 0 };
    let then = Run { temps: temps + outputs, arrays: arrays_end, outputs: 2 * temps + outputs, cb: 1 };
    let mut out = vec![t[0], 0];
    out.extend(decls);
    out.push(OP_DCL_OUTPUT_SIV | (4 << 24));
    out.extend(dst(0xF, T_OUTPUT, 0));
    out.push(POSITION);
    for o in 1..=2 {
        out.push(OP_DCL_OUTPUT | (3 << 24));
        out.extend(dst(0xF, T_OUTPUT, o));
    }
    out.extend([OP_DCL_TEMPS | (2 << 24), 2 * (temps + outputs)]);
    for run in [now, then] {
        out.extend(arrays.iter().flat_map(|a| [a[0], a[1] + run.arrays, a[2], a[3]]));
    }
    for run in [now, then] {
        append(&mut out, body, run).ok_or("an instruction it does not know")?;
    }
    for (o, run) in [(0, now), (1, now), (2, then)] {
        out.push(OP_MOV | (5 << 24));
        out.extend(dst(0xF, T_OUTPUT, o));
        out.extend(src_temp(0xE4, run.outputs + position));
    }
    out.push(OP_RET | (1 << 24));
    out[1] = out.len() as u32;

    let input = input_signature(code).ok_or("no input signature")?;
    let chunk = |kind: &[u8; 4], data: &[u8]| [&kind[..], &(data.len() as u32).to_le_bytes(), data].concat();
    let program: Vec<u8> = out.iter().flat_map(|w| w.to_le_bytes()).collect();
    let chunks = [input.to_vec(), chunk(b"OSGN", &signature()), chunk(if shex { b"SHEX" } else { b"SHDR" }, &program)];
    let head = 32 + 4 * chunks.len();
    let mut v = [&b"DXBC"[..], &[0; 16], &1u32.to_le_bytes()].concat();
    let size = head + chunks.iter().map(Vec::len).sum::<usize>();
    v.extend_from_slice(&(size as u32).to_le_bytes());
    v.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    let mut at = head;
    for c in &chunks {
        v.extend_from_slice(&(at as u32).to_le_bytes());
        at += c.len();
    }
    v.extend(chunks.concat());
    seal(&mut v);
    Ok(Twin { code: v, textures })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(body: &str) -> Vec<u8> {
        let hlsl = format!(
            "cbuffer C : register(b0) {{ float4 vp[4]; float4 bones[1024]; }}; cbuffer D : register(b1) {{ float4 other; }}; Texture2D t : register(t0); Texture2D far : register(t9); Buffer<float4> list : register(t1);
             struct V {{ float3 pos : POSITION; uint4 bone : BLENDINDICES; }}; struct O {{ float2 uv : TEXCOORD0; float4 pos : SV_Position; }};
             O main(V v) {{ O o; o.uv = v.pos.xy; {body} return o; }}"
        );
        crate::shaders::compile(&hlsl, "main", "vs_5_0").expect("compile")
    }

    const SKINNED: &str = "o.pos = mul(float4x4(vp[0], vp[1], vp[2], vp[3]), float4(v.pos + bones[v.bone.x].xyz, 1));";

    #[test]
    fn only_a_shader_that_looks_bones_up_has_a_skeleton() {
        assert_eq!(moves(&compile(SKINNED)), Some(Moves::Bones));
        assert_eq!(moves(&compile("o.pos = float4(v.pos + bones[3].xyz, 1);")), Some(Moves::Whole), "the buffer is large, but nothing looks a bone up");
        assert_eq!(moves(&compile("o.pos = float4(v.pos + vp[1].xyz, 1);")), None, "too few constants for a place");
        assert_eq!((moves(&[]), moves(b"DXBC")), (None, None));
    }

    #[test]
    fn a_shader_with_something_else_has_no_twin() {
        assert!(twin(&compile(SKINNED)).is_ok());
        for other in ["o.pos = list[v.bone.y] + bones[v.bone.x];", "o.pos = far.Load(int3(v.bone.xy, 0)) + bones[v.bone.x];", "o.pos = other + bones[v.bone.x];"] {
            assert!(twin(&compile(other)).is_err(), "{other}");
        }
        assert!(twin(&[]).is_err());
    }

    #[test]
    fn a_twin_says_whether_it_reads_textures() {
        assert!(!twin(&compile(SKINNED)).unwrap().textures);
        assert!(twin(&compile("o.pos = t.Load(int3(v.bone.xy, 0)) + bones[v.bone.x];")).unwrap().textures);
    }

    #[test]
    fn each_run_has_arrays_of_its_own() {
        let arrays = |code: &[u8]| {
            let (t, _) = tokens(code).unwrap();
            let (mut p, mut found) = (2, Vec::new());
            while let Some(len) = op_len(&t, p).filter(|_| p < t.len()) {
                if t[p] & 0x7FF == OP_DCL_INDEXABLE_TEMP {
                    found.push((t[p + 1], t[p + 2], t[p + 3]));
                }
                p += len;
            }
            found
        };
        let code = compile("float4 a[3]; [loop] for (uint i = 0; i < 3; i++) a[i] = bones[v.bone.x + i]; o.pos = a[v.bone.y];");
        let [(register, size, parts)] = arrays(&code)[..] else { panic!("the compiler made no array") };
        assert_eq!(arrays(&twin(&code).unwrap().code), [(register, size, parts), (2 * register + 1, size, parts)]);
    }

    #[test]
    fn a_cut_shader_is_refused_and_never_panics() {
        let code = compile(SKINNED);
        let (_, at, size) = shader_chunk(&code).unwrap();
        for n in (0..at + 8 + size).step_by(4) {
            assert!(twin(&code[..n]).is_err(), "cut at {n}");
        }
    }
}
