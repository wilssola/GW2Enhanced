//! Compiled shaders (DXBC): the container, its checksum, the token stream and the output signature. Plain data, tested on any computer.

pub fn rd32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off.checked_add(4)?)?.try_into().ok()?))
}

/// The four words of the MD5 variant the D3D runtime checks (bytes 4..20 of the container), over bytes 20.. .
pub fn checksum(code: &[u8]) -> [u32; 4] {
    let d = code.get(20..).unwrap_or(&[]);
    let n = d.len();
    let full = n / 64 * 64;
    let mut st = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for c in d[..full].chunks_exact(64) {
        md5_block(&mut st, c);
    }
    let last = &d[full..];
    let bits = (n as u32).wrapping_mul(8);
    let tail = (bits >> 2) | 1;
    let mut block = [0u8; 64];
    if last.len() >= 56 {
        block[..last.len()].copy_from_slice(last);
        block[last.len()] = 0x80;
        md5_block(&mut st, &block);
        let mut b2 = [0u8; 64];
        b2[0..4].copy_from_slice(&bits.to_le_bytes());
        b2[60..64].copy_from_slice(&tail.to_le_bytes());
        md5_block(&mut st, &b2);
    } else {
        block[0..4].copy_from_slice(&bits.to_le_bytes());
        block[4..4 + last.len()].copy_from_slice(last);
        block[4 + last.len()] = 0x80;
        block[60..64].copy_from_slice(&tail.to_le_bytes());
        md5_block(&mut st, &block);
    }
    st
}

fn md5_block(st: &mut [u32; 4], c: &[u8]) {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6,
        10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut m = [0u32; 16];
    for (i, w) in m.iter_mut().enumerate() {
        *w = u32::from_le_bytes([c[4 * i], c[4 * i + 1], c[4 * i + 2], c[4 * i + 3]]);
    }
    let (mut a, mut b, mut cc, mut d) = (st[0], st[1], st[2], st[3]);
    for i in 0..64 {
        let (f, g) = match i / 16 {
            0 => ((b & cc) | (!b & d), i),
            1 => ((d & b) | (!d & cc), (5 * i + 1) % 16),
            2 => (b ^ cc ^ d, (3 * i + 5) % 16),
            _ => (cc ^ (b | !d), (7 * i) % 16),
        };
        let k = ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
        let t = d;
        d = cc;
        cc = b;
        b = b.wrapping_add(a.wrapping_add(f).wrapping_add(k).wrapping_add(m[g]).rotate_left(S[i]));
        a = t;
    }
    st[0] = st[0].wrapping_add(a);
    st[1] = st[1].wrapping_add(b);
    st[2] = st[2].wrapping_add(cc);
    st[3] = st[3].wrapping_add(d);
}

/// Writes the checksum into the container.
pub fn seal(code: &mut [u8]) {
    let h = checksum(code);
    for (i, w) in h.iter().enumerate() {
        code[4 + 4 * i..8 + 4 * i].copy_from_slice(&w.to_le_bytes());
    }
}

/// Offset and size of the shader chunk (`SHDR` / `SHEX`) data.
pub fn shader_chunk(code: &[u8]) -> Option<(usize, usize, usize)> {
    if code.get(0..4)? != b"DXBC" {
        return None;
    }
    let n = rd32(code, 28)? as usize;
    if n > 64 {
        return None;
    }
    for i in 0..n {
        let off = rd32(code, 32 + 4 * i)? as usize;
        let cc = code.get(off..off.checked_add(4)?)?;
        if cc == b"SHDR" || cc == b"SHEX" {
            let size = rd32(code, off + 4)? as usize;
            code.get(off + 8..off.checked_add(8)?.checked_add(size)?)?;
            return Some((i, off, size));
        }
    }
    None
}

// ---- token stream ----

pub const OP_MOV: u32 = 0x36;
pub const OP_CUSTOMDATA: u32 = 0x35;
pub const OP_RET: u32 = 0x3E;
pub const OP_RETC: u32 = 0x3F;
pub const OP_DCL_TEMPS: u32 = 0x68;
pub const T_TEMP: u32 = 0;
pub const T_OUTPUT: u32 = 2;
pub const T_IMM32: u32 = 4;
pub const T_IMM64: u32 = 5;

pub fn is_decl(op: u32) -> bool {
    (0x58..=0x6A).contains(&op) || (0x8F..=0xA2).contains(&op) || op == 0xCE
}

pub fn op_len(t: &[u32], p: usize) -> Option<usize> {
    let tok = *t.get(p)?;
    let op = tok & 0x7FF;
    let len = if op == OP_CUSTOMDATA { *t.get(p + 1)? as usize } else { ((tok >> 24) & 0x7F) as usize };
    (len > 0).then_some(len)
}

pub fn dst(mask: u32, ty: u32, idx: u32) -> [u32; 2] {
    [2 | (mask << 4) | (ty << 12) | (1 << 20), idx]
}

pub fn src_temp(swz: u32, idx: u32) -> [u32; 2] {
    [2 | (1 << 2) | (swz << 4) | (T_TEMP << 12) | (1 << 20), idx]
}

// ---- output signature ----

/// An output of a shader: its register and what the system takes it for (1: the position).
pub struct Output {
    pub system: u32,
    pub register: u32,
}

/// The outputs of a shader, in any of the three forms a signature has.
pub fn outputs(code: &[u8]) -> Option<Vec<Output>> {
    if code.get(0..4)? != b"DXBC" {
        return None;
    }
    let chunks = rd32(code, 28)? as usize;
    for i in 0..chunks.min(64) {
        let off = rd32(code, 32 + 4 * i)? as usize;
        // OSG5 and OSG1 start every element with the number of its stream; OSG1 ends it with a precision.
        let (stride, stream) = match code.get(off..off.checked_add(4)?)? {
            b"OSGN" => (24, 0),
            b"OSG5" => (28, 4),
            b"OSG1" => (32, 4),
            _ => continue,
        };
        let size = rd32(code, off + 4)? as usize;
        let data = code.get(off + 8..off.checked_add(8)?.checked_add(size)?)?;
        let count = rd32(data, 0)? as usize;
        return (0..count.min(64)).map(|e| 8 + e * stride + stream).map(|at| Some(Output { system: rd32(data, at + 8)?, register: rd32(data, at + 16)? })).collect();
    }
    None
}
