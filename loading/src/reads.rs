//! Reads of the game's files that really go side by side.
//!
//! The game asks Windows for a part of a file and goes on without waiting for it; that is how it can have many on the
//! way, and a modern disk only gives what it can when it has many. All are asked for by one thread, though, and Wine
//! reads a file while it is being asked: there the disk has one read at a time, and the thread does nothing but wait
//! for it. Here threads of the mod do the asking. The game is told in the same way as ever that a part has come.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::available_parallelism;

use retour::GenericDetour;

use crate::game::Game;

/// Threads that ask, per thread of the processor: as many as there are files at once (`files.rs`).
const READS_PER_THREAD: usize = 2;

/// Asks Windows for what an operation is about, and sees to it if that fails. `(file, operation)`.
const ISSUE: &str = "48 89 6C 24 18 48 89 74 24 20 41 56 48 83 EC 30 48 8B 6A 18 48 8B F2 4C 8B F1 48 85 ED 74 04 83 4A 34 04 8B 52 50 48 89 5C 24 40 48 89 7C 24 48 85 D2 74 5E 83 EA 01 74 2A 83 EA 01 74 4D 83 FA 01 74 19 4C 8D 05 ?? ?? ?? ?? BA ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? CC C7 46 50 01 00 00 00 8B 9E 84 00 00 00 48 8B 7E 70 E8 ?? ?? ?? ?? 45 33 C9 48 89 74 24 20 44 8B C3 48 8B D7 48 8B C8 FF 15 ?? ?? ?? ?? EB 2D C7 46 50 00 00 00 00 8B 9E 84 00 00 00 48 8B 7E 70 E8 ?? ?? ?? ?? 45 33 C9 48 89 74 24 20 44 8B C3 48 8B D7 48 8B C8 FF 15 ?? ?? ?? ?? 85 C0 75 2C FF 15 ?? ?? ?? ?? 3D E5 03 00 00 74 1F";
/// In an operation: the event of those that are waited for on the spot, and what it is.
const EVENT: usize = 0x18;
const KIND: usize = 0x50;
/// A read that has not been asked for yet.
const READ: u32 = 2;

type IssueFn = unsafe extern "system" fn(usize, usize);

/// What is to be done by whichever thread is free.
struct Line<T> {
    waiting: Mutex<VecDeque<T>>,
    more: Condvar,
}

impl<T> Line<T> {
    const fn new() -> Line<T> {
        Line {
            waiting: Mutex::new(VecDeque::new()),
            more: Condvar::new(),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, VecDeque<T>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn put(&self, what: T) {
        self.waiting().push_back(what);
        self.more.notify_one();
    }

    fn take(&self) -> T {
        let mut waiting = self.waiting();
        loop {
            if let Some(first) = waiting.pop_front() {
                return first;
            }
            waiting = self.more.wait(waiting).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct Read {
    file: usize,
    operation: usize,
}

static GAMES: OnceLock<GenericDetour<IssueFn>> = OnceLock::new();
static LINE: Line<Read> = Line::new();

/// Has several reads on the way at once. To be called before the game's own code runs.
pub fn install(game: &Game) -> Result<(), String> {
    install_with(
        game,
        READS_PER_THREAD * available_parallelism().map_err(|e| e.to_string())?.get(),
    )
}

pub fn install_with(game: &Game, threads: usize) -> Result<(), String> {
    let issue = game
        .find(ISSUE)
        .ok_or("the asking for a part of a file not found in this version of the game")?;
    let text = |e: retour::Error| e.to_string();
    unsafe {
        let detour = GenericDetour::new(
            std::mem::transmute::<usize, IssueFn>(game.base + issue),
            on_issue as IssueFn,
        )
        .map_err(text)?;
        let detour = GAMES.get_or_init(|| detour);
        for _ in 0..threads {
            std::thread::Builder::new()
                .name("gw2enhanced-read".into())
                .spawn(ask)
                .map_err(|e| e.to_string())?;
        }
        detour.enable().map_err(text)
    }
}

fn ask() {
    let Some(issue) = GAMES.get() else { return }; // cannot happen: it is stored before this is started
    loop {
        let read = LINE.take();
        // Once Windows has been asked, the operation is no longer there to be looked at: the game may be done with it.
        unsafe { issue.call(read.file, read.operation) };
    }
}

unsafe extern "system" fn on_issue(file: usize, operation: usize) {
    let Some(issue) = GAMES.get() else { return }; // cannot happen: it is stored before it is enabled
    let (kind, event) = unsafe {
        (
            *((operation + KIND) as *const u32),
            *((operation + EVENT) as *const usize),
        )
    };
    if kind == READ && event == 0 {
        LINE.put(Read { file, operation });
    } else {
        unsafe { issue.call(file, operation) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::tests::{made_of, with_the_file};
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Duration;

    #[test]
    fn it_is_found_in_the_game() {
        with_the_file(|game, known| {
            let found = game.find(ISSUE);
            assert!(found.is_some());
            assert!(!known || found == Some(0x9d69c0));
        });
    }

    #[test]
    fn a_program_that_reads_otherwise_is_left_alone() {
        assert!(install_with(&made_of(&[0; 0x1000], &[]), 1).is_err());
    }

    #[test]
    fn as_many_are_done_at_once_as_there_are_threads() {
        const THREADS: usize = 4;
        const ROUNDS: usize = 50;
        static WORK: Line<Arc<Barrier>> = Line::new();
        let (done, all_done) = mpsc::channel();
        for _ in 0..THREADS {
            let done = done.clone();
            std::thread::spawn(move || while done.send(WORK.take().wait().is_leader()).is_ok() {});
        }
        for _ in 0..ROUNDS {
            // None is done until all are being done.
            let together = Arc::new(Barrier::new(THREADS));
            (0..THREADS).for_each(|_| WORK.put(together.clone()));
        }
        let leaders = (0..THREADS * ROUNDS)
            .filter(|_| {
                all_done
                    .recv_timeout(Duration::from_secs(10))
                    .expect("they go one by one")
            })
            .count();
        assert_eq!(leaders, ROUNDS);
    }
}
