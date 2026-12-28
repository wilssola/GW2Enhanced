//! Which rigid objects move by themselves, for their vectors (`objects.rs`): weapons, pieces that hang from an armour, doors.
//!
//! They have no skeleton: the engine places them with a matrix of their own, right after the camera's in vertex constant buffer 0. Most
//! of what is drawn that way is scenery that never moves, and drawing all of it again would be waste. So the place of each object is
//! read back from time to time, without waiting for the card, and only what changed place is followed.

use std::collections::{HashMap, VecDeque};

use crate::com::{Obj, Owned, buffer_width, vfn, vt};
use crate::scene::{BACK, CopyRegionFn, CreateBufferFn, MapFn, UnmapFn, find_matrix};
use crate::objects::Key;

/// Constants read of an object: the matrices are in the first 32 rows of every shader seen.
const SAMPLE_ROWS: usize = 32;
const SAMPLE_BYTES: u32 = SAMPLE_ROWS as u32 * 16;
/// Objects read per frame. All of a full scene (300) are looked at within `EVERY` frames.
const BATCH: usize = 64;
/// Batches on their way back: one per frame until the first is asked for.
const BATCHES: usize = BACK as usize + 1;
/// Frames between two looks at an object.
const EVERY: u32 = 8;
/// Frames an object is followed after it was seen in another place.
const STAYS: u32 = 64;
/// Frames after which an object that is not drawn any more is forgotten.
const FORGET: u32 = 600;
/// Looks without a place after which a shader is left alone.
const MAX_MISSES: u32 = 4;

type Place = [[f32; 4]; 3];

/// Where the object of these constants is: the three rows after the camera's matrix, if they turn, scale evenly and move. None too
/// for rows that belong to the camera (its view matrix has the same shape; grass keeps it there).
pub fn place(rows: &[[f32; 4]], aspect: f64) -> Option<Place> {
    let camera = find_matrix(rows, aspect)?;
    let m: Place = rows.get(camera + 4..camera + 7)?.try_into().ok()?;
    if m.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let dot = |a: &[f32; 4], b: &[f32; 4]| (0..3).map(|i| a[i] as f64 * b[i] as f64).sum::<f64>();
    let size = dot(&m[0], &m[0]);
    let even = |a: f64| (a / size - 1.0).abs() < 0.05;
    let square = |a: f64| a.abs() < 0.01 * size;
    let turns = size > 1e-6 && even(dot(&m[1], &m[1])) && even(dot(&m[2], &m[2])) && square(dot(&m[0], &m[1])) && square(dot(&m[0], &m[2])) && square(dot(&m[1], &m[2]));
    let ahead = &rows[camera + 3];
    let of_camera = m.iter().any(|r| dot(r, ahead).powi(2) > (1.0 - 1e-7) * size * dot(ahead, ahead));
    (turns && !of_camera).then_some(m)
}

#[derive(Default)]
struct Seen {
    place: Option<Place>,
    /// Frame of the next look.
    look: u32,
    /// Followed before this frame.
    until: u32,
    drawn: u32,
}

/// Constants on their way back from the card.
struct Batch {
    buffer: Owned,
    keys: Vec<Key>,
    /// Frame it was filled in.
    filled: u32,
}

impl Batch {
    fn due(&self, now: u32) -> bool {
        now.wrapping_sub(self.filled) >= BACK
    }
}

/// Belongs to one device.
#[derive(Default)]
pub struct Movers {
    frame: u32,
    seen: HashMap<Key, Seen>,
    /// The batch being filled is the last one.
    batches: VecDeque<Batch>,
    free: Vec<Batch>,
    open: bool,
    /// Looks without a place, by shader.
    misses: HashMap<u32, u32>,
}

impl Movers {
    pub fn next_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self.frame.is_multiple_of(FORGET) {
            let now = self.frame;
            self.seen.retain(|_, s| now.wrapping_sub(s.drawn) < FORGET);
        }
    }

    /// Whether the objects of this shader are worth looking at.
    pub fn knows(&self, shader: u32) -> bool {
        self.misses.get(&shader).is_none_or(|n| *n < MAX_MISSES)
    }

    /// An object is drawn with the constants `cb`: whether it moves by itself.
    ///
    /// # Safety
    /// `ctx`: the game's live immediate context, on `dev`; `cb`: a live buffer of it, or null.
    pub unsafe fn follows(&mut self, dev: Obj, ctx: Obj, key: Key, cb: Obj) -> bool {
        let now = self.frame;
        let s = self.seen.entry(key).or_default();
        s.drawn = now;
        let (look, follows) = (s.look <= now, now < s.until);
        if look && unsafe { self.sample(dev, ctx, key, cb) } {
            self.seen.entry(key).or_default().look = now + EVERY;
        }
        follows
    }

    unsafe fn sample(&mut self, dev: Obj, ctx: Obj, key: Key, cb: Obj) -> bool {
        let bytes = unsafe { buffer_width(cb) }.min(SAMPLE_BYTES);
        if bytes == 0 || !(self.open || unsafe { self.open_batch(dev) }) {
            return false;
        }
        let Some(b) = self.batches.back_mut().filter(|b| b.keys.len() < BATCH) else { return false };
        unsafe {
            let copy: CopyRegionFn = std::mem::transmute(vfn(ctx, vt::CTX_COPY_SUBRESOURCE_REGION));
            copy(ctx, b.buffer.0, 0, b.keys.len() as u32 * SAMPLE_BYTES, 0, 0, cb, 0, &[0, 0, 0, bytes, 1, 1]);
        }
        b.keys.push(key);
        true
    }

    unsafe fn open_batch(&mut self, dev: Obj) -> bool {
        if self.batches.len() >= BATCHES {
            return false;
        }
        let batch = self.free.pop().or_else(|| unsafe {
            let mut b: Obj = std::ptr::null_mut();
            let create: CreateBufferFn = std::mem::transmute(vfn(dev, vt::DEV_CREATE_BUFFER));
            let made = create(dev, &[BATCH as u32 * SAMPLE_BYTES, 3 /* STAGING */, 0, 0x20000 /* READ */, 0, 0], std::ptr::null(), &mut b) >= 0;
            (made && !b.is_null()).then(|| Batch { buffer: Owned(b), keys: Vec::new(), filled: 0 })
        });
        let batch = batch.map(|b| Batch { filled: self.frame, ..b });
        self.open = batch.is_some();
        self.batches.extend(batch);
        self.open
    }

    /// The pass is over: takes the batches that are back; never waits. `aspect`: of the picture.
    ///
    /// # Safety
    /// As `follows`.
    pub unsafe fn read(&mut self, ctx: Obj, aspect: f64) {
        self.open = false;
        while let Some(mut b) = self.batches.pop_front_if(|b| b.due(self.frame)) {
            let mut m = [0usize; 3];
            let r = unsafe {
                let map: MapFn = std::mem::transmute(vfn(ctx, vt::CTX_MAP));
                map(ctx, b.buffer.0, 0, 1 /* READ */, 0x100000 /* DO_NOT_WAIT */, &mut m)
            };
            if r as u32 == 0x887a_000a {
                self.batches.push_front(b); // DXGI_ERROR_WAS_STILL_DRAWING
                return;
            }
            let keys = std::mem::take(&mut b.keys);
            if r >= 0 && m[0] != 0 {
                let rows = unsafe { std::slice::from_raw_parts(m[0] as *const [f32; 4], BATCH * SAMPLE_ROWS) };
                for (key, rows) in keys.iter().zip(rows.chunks_exact(SAMPLE_ROWS)) {
                    self.seen_at(*key, place(rows, aspect));
                }
                unsafe {
                    let unmap: UnmapFn = std::mem::transmute(vfn(ctx, vt::CTX_UNMAP));
                    unmap(ctx, b.buffer.0, 0);
                }
            }
            self.free.push(b);
        }
    }

    fn seen_at(&mut self, key: Key, place: Option<Place>) {
        let Some(place) = place else {
            *self.misses.entry(key.shader).or_default() += 1;
            return;
        };
        self.misses.insert(key.shader, 0);
        if let Some(s) = self.seen.get_mut(&key) {
            if s.place.is_some_and(|p| p != place) {
                s.until = self.frame + STAYS;
            }
            s.place = Some(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASPECT: f64 = 16.0 / 9.0;
    /// A camera that looks along z, from the origin.
    const CAMERA: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 16.0 / 9.0, 0.0, 0.0], [0.0, 0.0, 1.0, -1.0], [0.0, 0.0, 1.0, 0.0]];
    const TURNED: Place = [[0.6, 0.0, 0.8, 10.0], [0.0, 1.0, 0.0, 20.0], [-0.8, 0.0, 0.6, 30.0]];

    fn constants(at: usize, place: Place) -> Vec<[f32; 4]> {
        let mut rows = vec![[0f32; 4]; SAMPLE_ROWS];
        rows[at..at + 4].copy_from_slice(&CAMERA);
        rows[at + 4..at + 7].copy_from_slice(&place);
        rows
    }

    fn key(shader: u32) -> Key {
        Key { shader, vertices: (1, 0), indices: (2, 0), count: 3, start: 0, base: 0, turn: 0 }
    }

    #[test]
    fn the_place_is_the_matrix_after_the_camera_s() {
        for at in [1, 6] {
            assert_eq!(place(&constants(at, TURNED), ASPECT), Some(TURNED));
        }
        let half = TURNED.map(|r| [r[0] / 2.0, r[1] / 2.0, r[2] / 2.0, r[3]]);
        assert_eq!(place(&constants(6, half), ASPECT), Some(half), "a smaller one");
    }

    #[test]
    fn other_rows_are_not_a_place() {
        let view = [[1.0, 0.0, 0.0, 5.0], [0.0, 1.0, 0.0, 6.0], [0.0, 0.0, 1.0, 7.0]];
        assert_eq!(place(&constants(6, view), ASPECT), None, "the camera's own axes");
        assert_eq!(place(&constants(6, [[0.0; 4]; 3]), ASPECT), None);
        assert_eq!(place(&constants(6, [[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]]), ASPECT), None, "not a turn");
        assert_eq!(place(&constants(25, TURNED)[..31], ASPECT), None, "cut off");
        assert_eq!(place(&[], ASPECT), None);
    }

    #[test]
    fn a_batch_is_not_asked_for_in_the_frames_right_after_it() {
        let b = Batch { buffer: Owned(std::ptr::null_mut()), keys: Vec::new(), filled: u32::MAX };
        assert!(!b.due(u32::MAX) && !b.due(BACK.wrapping_sub(2)));
        assert!(b.due(BACK.wrapping_sub(1)));
    }

    #[test]
    fn what_changes_place_is_followed_for_a_while() {
        let mut m = Movers { frame: 100, ..Default::default() };
        m.seen.insert(key(1), Seen::default());
        m.seen_at(key(1), Some(TURNED));
        assert_eq!(m.seen[&key(1)].until, 0, "the first look says nothing");
        m.seen_at(key(1), Some(TURNED));
        assert_eq!(m.seen[&key(1)].until, 0, "it stands still");
        let mut moved = TURNED;
        moved[0][3] += 0.01;
        m.seen_at(key(1), Some(moved));
        assert_eq!(m.seen[&key(1)].until, 100 + STAYS);
    }

    #[test]
    fn a_shader_that_never_has_a_place_is_left_alone() {
        let mut m = Movers::default();
        for _ in 0..MAX_MISSES {
            assert!(m.knows(7));
            m.seen_at(key(7), None);
        }
        assert!(!m.knows(7) && m.knows(8));
    }

    #[test]
    fn what_is_not_drawn_any_more_is_forgotten() {
        let mut m = Movers { frame: 2 * FORGET - 1, ..Default::default() };
        m.seen.insert(key(1), Seen { drawn: 10, ..Default::default() });
        m.seen.insert(key(2), Seen { drawn: 2 * FORGET - 5, ..Default::default() });
        m.next_frame();
        assert!(!m.seen.contains_key(&key(1)) && m.seen.contains_key(&key(2)));
    }
}
