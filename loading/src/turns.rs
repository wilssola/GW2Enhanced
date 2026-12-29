//! Jobs that wait for the disk side by side, and are still handed over one at a time and in the order they were asked
//! for.

use std::sync::{Condvar, Mutex, MutexGuard};

/// The number of a job, in the order they are taken.
pub type Turn = u64;

/// A file of an archive: the archive and what the file is known by in it.
pub type File = (usize, u64);

struct State {
    taken: Turn,
    finished: Turn,
    /// The job nothing may start after until it is finished.
    alone: Option<Turn>,
    /// The files being read.
    open: Vec<File>,
}

/// Those who wait for their turn do so in this many places, so that few are woken who have to go on waiting.
const PLACES: usize = 128;

pub struct Turns {
    state: Mutex<State>,
    turn: [Condvar; PLACES],
    alone_is_over: Condvar,
    closed: Condvar,
}

impl Turns {
    pub const fn new() -> Turns {
        Turns {
            state: Mutex::new(State {
                taken: 0,
                finished: 0,
                alone: None,
                open: Vec::new(),
            }),
            turn: [const { Condvar::new() }; PLACES],
            alone_is_over: Condvar::new(),
            closed: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Comes back when it is so; whoever makes it so tells `told`.
    fn when(&self, told: &Condvar, ready: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        told.wait_while(self.state(), |s| !ready(s))
            .unwrap_or_else(|e| e.into_inner())
    }

    fn place(&self, turn: Turn) -> &Condvar {
        &self.turn[turn as usize % PLACES]
    }

    /// Takes the next job, if `next` has one. One that is not `together` with others waits for those before it and
    /// holds up those after.
    pub fn take<J>(&self, next: impl FnOnce() -> Option<J>, together: impl FnOnce(&J) -> bool) -> Option<(J, Turn)> {
        let mut state = self.when(&self.alone_is_over, |s| s.alone.is_none());
        let job = next()?;
        let turn = state.taken;
        state.taken += 1;
        if !together(&job) {
            state.alone = Some(turn);
            drop(state);
            self.wait(turn);
        }
        Some((job, turn))
    }

    /// Comes back when all the jobs before this one are finished.
    pub fn wait(&self, turn: Turn) {
        drop(self.when(self.place(turn), |s| s.finished == turn));
    }

    pub fn finish(&self, turn: Turn) {
        let mut state = self.when(self.place(turn), |s| s.finished == turn);
        state.finished += 1;
        self.place(turn + 1).notify_all();
        if state.alone == Some(turn) {
            state.alone = None;
            self.alone_is_over.notify_all();
        }
    }

    /// Comes back when nobody else reads the file: the game refuses to open it twice.
    pub fn open(&self, file: File) {
        self.when(&self.closed, |s| !s.open.contains(&file)).open.push(file);
    }

    pub fn close(&self, file: File) {
        self.state().open.retain(|f| *f != file);
        self.closed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use std::time::Duration;

    #[test]
    fn jobs_overlap_and_are_handed_over_in_order() {
        const ALONE: u32 = 50;
        let turns = Turns::new();
        let jobs = Mutex::new((0..100).collect::<VecDeque<u32>>());
        let (handed, now, most) = (Mutex::new(Vec::new()), AtomicU32::new(0), AtomicU32::new(0));
        let is_open: [AtomicBool; 3] = Default::default();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    while let Some((job, turn)) = turns.take(|| jobs.lock().unwrap().pop_front(), |j| *j != ALONE) {
                        let file = (1, u64::from(job % 3));
                        turns.open(file);
                        most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                        if job == ALONE {
                            assert_eq!(now.load(SeqCst), 1);
                        }
                        assert!(
                            !is_open[file.1 as usize].swap(true, SeqCst),
                            "the file is read twice at once"
                        );
                        // The later ones are done sooner.
                        std::thread::sleep(Duration::from_millis(u64::from(3 - job % 3)));
                        is_open[file.1 as usize].store(false, SeqCst);
                        now.fetch_sub(1, SeqCst);
                        turns.close(file);
                        turns.wait(turn);
                        handed.lock().unwrap().push(job);
                        turns.finish(turn);
                    }
                });
            }
        });
        assert!(handed.into_inner().unwrap().into_iter().eq(0..100));
        assert_eq!(most.into_inner(), 3, "as many as there are files");
    }
}
