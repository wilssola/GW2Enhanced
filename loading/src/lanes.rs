//! What the game needs to read and unpack a file, more than once: it has one of each per archive, and so reads one file
//! at a time.

use std::alloc::{Layout, alloc_zeroed, handle_alloc_error};

/// What unpacks a file, and where the last things in it are: the address of its window, and the window itself.
const UNPACKER: usize = 0x5a3a8;
const WINDOW_AT: usize = 0x4a3a0;
const WINDOW: usize = 0x4a3a8;
/// Two buffers of 64 KB after their addresses: one is read while the other is unpacked.
const BUFFERS: usize = 0x20010;
const FIRST_BUFFER: usize = 0x10;
const SECOND_BUFFER: usize = 0x10010;

const FREE: usize = 0;
/// The game is starting a file with it, and it is not known which one yet. No address is this.
const STARTING: usize = 1;

/// The addresses of an unpacker and its buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub unpacker: usize,
    pub buffers: usize,
}

impl Lane {
    /// One like those the game makes. It is kept for good.
    pub fn new() -> Lane {
        let memory = |bytes: usize| {
            let layout = Layout::from_size_align(bytes, 16).expect("a small size");
            let p = unsafe { alloc_zeroed(layout) };
            if p.is_null() {
                handle_alloc_error(layout)
            } else {
                p as usize
            }
        };
        let put = |at: usize, address: usize| unsafe { *(at as *mut usize) = address };
        let lane = Lane {
            unpacker: memory(UNPACKER),
            buffers: memory(BUFFERS),
        };
        put(lane.unpacker + WINDOW_AT, lane.unpacker + WINDOW);
        put(lane.buffers, lane.buffers + FIRST_BUFFER);
        put(lane.buffers + 8, lane.buffers + SECOND_BUFFER);
        lane
    }
}

/// The lanes of an archive: the game's own is the first.
struct Archive {
    queue: usize,
    own: Lane,
    /// Made when first needed.
    more: Vec<Lane>,
    /// The request each is used for.
    used: Vec<usize>,
}

/// Which lanes are in use. The game does all of this under one lock of its own.
pub struct Lanes {
    archives: Vec<Archive>,
    /// Lanes per archive.
    count: usize,
}

impl Lanes {
    pub fn new(count: usize) -> Lanes {
        Lanes {
            archives: Vec::new(),
            count,
        }
    }

    fn archive(&mut self, queue: usize) -> Option<&mut Archive> {
        self.archives.iter_mut().find(|a| a.queue == queue)
    }

    /// A free lane to start a request with, and its number. `own`: the one the game made for this queue.
    pub fn take(&mut self, queue: usize, own: Lane) -> Option<(usize, Lane)> {
        if self.archive(queue).is_none() {
            self.archives.push(Archive {
                queue,
                own,
                more: Vec::new(),
                used: vec![FREE; self.count],
            });
        }
        let archive = self.archive(queue)?;
        // Another archive can get the address of one that was closed.
        archive.own = own;
        let i = archive.used.iter().position(|u| *u == FREE)?;
        archive.used[i] = STARTING;
        if i > archive.more.len() {
            // The first free one is the next to be made.
            archive.more.push(Lane::new());
        }
        Some((i, if i == 0 { own } else { archive.more[i - 1] }))
    }

    /// The game started `request` with lane `i`, or had none to start (0).
    pub fn started(&mut self, queue: usize, i: usize, request: usize) {
        if let Some(archive) = self.archive(queue) {
            if request != FREE {
                archive.used[i] = request;
            } else if archive.used[i] == STARTING {
                archive.used[i] = FREE;
            }
        }
    }

    /// `request` is over: it can be so before the game is done starting it. Gives the queue's own lane.
    pub fn over(&mut self, queue: usize, request: usize) -> Option<Lane> {
        let archive = self.archive(queue)?;
        let of = |r: usize| archive.used.iter().position(|u| *u == r);
        let i = of(request).or_else(|| of(STARTING))?;
        archive.used[i] = FREE;
        Some(archive.own)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANES: usize = 4;
    const OWN: Lane = Lane {
        unpacker: 0x100,
        buffers: 0x200,
    };

    #[test]
    fn there_are_so_many_lanes_and_no_more() {
        let mut lanes = Lanes::new(LANES);
        let mut seen = Vec::new();
        for i in 0..LANES {
            let (n, lane) = lanes.take(7, OWN).expect("a lane");
            assert_eq!(n, i);
            assert!(!seen.contains(&lane));
            seen.push(lane);
            lanes.started(7, n, 0x1000 + i);
        }
        assert_eq!(seen[0], OWN);
        assert_eq!(lanes.take(7, OWN), None);
        assert_eq!(lanes.take(8, OWN), Some((0, OWN)), "another archive has its own");
        assert_eq!(lanes.over(7, 0x1002), Some(OWN));
        assert_eq!(lanes.take(7, OWN), Some((2, seen[2])), "and they are used again");
        lanes.started(7, 2, 0);
        assert_eq!(lanes.take(7, OWN), Some((2, seen[2])), "there was nothing to start");
    }

    #[test]
    fn a_request_can_be_over_before_it_has_started() {
        let mut lanes = Lanes::new(LANES);
        assert_eq!(lanes.take(7, OWN), Some((0, OWN)));
        lanes.over(7, 0x1000);
        // From inside of it the next one is started, with the same lane.
        assert_eq!(lanes.take(7, OWN), Some((0, OWN)));
        lanes.started(7, 0, 0x2000);
        lanes.started(7, 0, 0);
        assert_eq!(lanes.take(7, OWN).map(|t| t.0), Some(1), "the next one keeps it");
        assert_eq!(lanes.over(7, 0x2000), Some(OWN));
    }

    #[test]
    fn a_new_lane_is_laid_out_as_the_games() {
        let lane = Lane::new();
        let at = |a: usize| unsafe { *(a as *const usize) };
        assert_eq!(at(lane.unpacker + 0x4a3a0), lane.unpacker + 0x4a3a8);
        assert_eq!(
            (at(lane.buffers), at(lane.buffers + 8)),
            (lane.buffers + 0x10, lane.buffers + 0x10010)
        );
    }
}
