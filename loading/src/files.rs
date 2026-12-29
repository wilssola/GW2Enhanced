//! Several files at once.
//!
//! The game asks for all it loads through one thread (`SerialLoader`), which waits for a file to be read and unpacked
//! before it goes for the next: on the way to a large map two hundred of them wait in line while the disk and most of
//! the processor have nothing to do. Two things keep it so, and both are changed:
//!
//! - There is one such thread because the game asks for one. It asks for more here, and `turns.rs` has them wait for
//!   the files side by side. Whatever else they do is still done one at a time and in the same order, so the rest of
//!   the game sees what it always did.
//! - An archive has one unpacker and one pair of buffers, and starts a file when the one before is over. It gets more
//!   (`lanes.rs`).
//!
//! The game also wakes all of these threads for every file it asks for. Here it wakes one.
//!
//! There are twice as many files at once as the processor has threads, so that none of them waits for the disk. The
//! unpacking is done by the game's own workers: one for every thread of the processor but two.
//!
//! All of it is found by its bytes, and everything must be there before anything is changed. It is changed before the
//! game's own code runs for the first time.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::available_parallelism;

use retour::GenericDetour;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::{
    CRITICAL_SECTION, EnterCriticalSection, GetCurrentProcess, LeaveCriticalSection,
};

use crate::game::Game;
use crate::lanes::{Lane, Lanes};
use crate::turns::{File, Turn, Turns};

/// Files at once, per thread of the processor: while a part of one is read, another is unpacked.
const LANES_PER_THREAD: usize = 2;
/// Threads that wait for files. Many more than files read at once: a large one takes a tenth of a second to unpack, and
/// holds up the handing over of all that come after it. Those can be read in the meantime, but each needs its thread
/// until it is handed over.
const LOADERS: usize = 128;

/// Makes the thread that loads: how many, their name, what they work through.
const CREATE: &str = "41 B8 01 00 00 00 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E9 ?? ?? ?? ??";
const CREATE_COUNT: usize = 2;
const CREATE_NAME: usize = 13;
const CREATE_WORK: usize = 20;
const NAME: &str = "SerialLoader";
/// What such a thread does: takes jobs from five lists, those of the first before those of the second, and runs them.
const RUN: &str = "48 89 5C 24 10 48 89 6C 24 18 56 57 41 56 48 83 EC 20 48 8B FA 4C 8B F1 0F 1F 84 00 00 00 00 00 49 8B 06 BA FF FF FF FF 49 8B CE FF 50 08 8B E8 48 8D 97 A8 00 00 00 48 8D 4C 24 40 E8 ?? ?? ?? ?? 83 3F 00 75 28 33 D2 48 8D 4F 18 0F 1F 40 00 48 8B 01 A8 01 74 04 33 DB EB 03 48 8B 19 48 85 DB 75 33 FF C2 48 83 C1 20 83 FA 05 72 E2 48 8B 4C 24 40 48 85 C9 74 05 E8 ?? ?? ?? ?? 85 ED 75 9F 48 8B 5C 24 48 33 C0 48 8B 6C 24 50 48 83 C4 20 41 5E 5F 5E C3 4C 8B 03 48 8B 53 08 48 8B 03 48 83 E2 FE 48 8B 48 08 48 83 E1 FE 48 2B D1 4C 89 04 1A 48 8B 0B 48 8B 43 08 48 89 41 08";
const PAUSED: usize = 0;
const FIRST_JOBS: usize = 0x18;
const LIST: usize = 0x20;
const LISTS: usize = 5;
const JOBS_LOCK: usize = 0xa8;
/// Wakes all such threads, whatever they are at. It is called while holding `JOBS_LOCK`: for every new job, and when
/// they are to go on.
const WAKE: &str = "48 89 5C 24 10 48 89 74 24 18 57 48 83 EC 30 48 8D B9 FC 00 00 00 33 DB 8B 07 48 8B F1 85 C0 74 21 89 5C 24 40 3B D8 73 29 48 8B 86 F0 00 00 00 48 8B 0C D8 48 8B 01 FF 50 28 8B 07 FF C3 3B D8 72 DF";
/// Where a thread starts: it runs what it was made for, and gives it not its own address but that of the part of it
/// that waits.
const THREAD_START: &str = "48 8B 47 50 48 8D 4F 08 48 8B 57 58 48 85 FF 48 0F 44 CB FF D0";
const THREAD_WAITS_AT: usize = 8;
/// A method of that part: it waits. And one of the thread: it ends the wait.
const WAIT: usize = 1;
const END_WAIT: usize = 5;
/// Starts such a thread; the operand that ends at `START_THREAD_RUN` is `RUN`.
const START_THREAD: &str = "48 8B 83 F0 00 00 00 4C 8D 44 24 50 8B CF 48 8B D3 4C 8D 0C C8 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? FF C7 3B FE 72 B0";
const START_THREAD_RUN: usize = 28;
/// A job of these lists: it goes on to what it is for.
const JOB: &str = "40 53 48 83 EC 20 48 8B D9 48 85 C9 75 19 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B CB 48 83 C4 20 5B E9 ?? ?? ?? ??";
const JOB_FOR: usize = 52;
/// The jobs that read a file call `LOAD` this close to their start.
const CALLS_LOAD: usize = 0x40;
/// Reads a whole file: opens it, waits until it is read and unpacked, closes it.
const LOAD: &str = "40 53 48 83 EC 50 48 8B D9 48 8B 49 20 48 8B 01 44 8B 4B 10 44 0F B6 43 04 8B 13 4C 8B 90 C8 00 00 00 48 8D 44 24 60 48 89 44 24 48 48 8D 05 ?? ?? ?? ?? C7 44 24 40 00 00 00 00 48 89 5C 24 38 48 89 44 24 30 48 8D 05 ?? ?? ?? ?? 48 89 44 24 28 8B 43 14 89 44 24 20 41 FF D2 89 44 24 68 85 C0 74 6B 83 7C 24 60 00 75 64 48 8D 4B 38 E8 ?? ?? ?? ?? 48 8B 4B 20 4C 8D 4C 24 68 44 0F B6 43 04 8B 13 C7 43 1C 01 00 00 00 48 8B 01 FF 50 78";
const LOAD_FILE: usize = 0;
const LOAD_STREAM: usize = 4;
const LOAD_ARCHIVE: usize = 0x20;
const ARCHIVE_OPEN: usize = 0xc8;
/// Opens a file of an archive. It first looks it up, under the lock of all archives.
const OPEN: &str = "44 88 44 24 18 89 54 24 10 55 53 57 41 54 41 55 41 56 41 57 48 8B EC 48 81 EC 80 00 00 00 48 8B 85 88 00 00 00 4C 8D 65 F4 48 85 C0 4C 8B F9 48 8D 0D ?? ?? ?? ?? 45 8B E9 4C 0F 45 E0 41 0F B6 D8 45 33 F6 8B FA 45 89 34 24 E8 ?? ?? ?? ?? 49 8B 4F 10 48 8D 45 F8 48 89 44 24 30 4C 8D 8D 88 00 00 00 48 8D 45 40 44 89 B5 88 00 00 00 48 89 44 24 28 44 0F B6 C3 48 8D 45 F0 44 89 75 F0 8B D7 48 89 44 24 20 44 89 75 40 4C 89 75 F8 E8 ?? ?? ?? ?? 85 C0";
const OPEN_LOCK: usize = 54;
const OPEN_LOOK_UP: usize = 147;
const ARCHIVE_INDEX: usize = 0x10;
/// Makes the unpacker and the buffers of an archive, as `Lane::new` does.
const MAKE_LANE: &str = "BA A8 A3 05 00 41 8B CF 48 89 6C 24 20 E8 ?? ?? ?? ?? 48 8D 88 A8 A3 04 00 48 89 88 A0 A3 04 00 48 89 87 90 00 00 00 E8 ?? ?? ?? ?? 89 6C 24 38 45 33 C9 89 44 24 30 45 33 C0 89 6C 24 28 BA 10 00 02 00 41 8B CF 48 89 6C 24 20 E8 ?? ?? ?? ?? 48 8D 48 10 48 89 08 48 8D 88 10 00 01 00 48 89 48 08 48 89 87 98 00 00 00";
/// Starts the next request of an archive's queue, if none is being read.
const NEXT: &str = "48 89 5C 24 20 55 48 83 EC 20 48 8B D9 33 D2 48 83 E9 80 41 B8 01 00 00 00 E8 ?? ?? ?? ?? 85 C0 0F 84 ?? ?? ?? ?? 48 89 7C 24 40 48 8D 53 20 48 8D 4C 24 30 33 FF E8 ?? ?? ?? ?? 48 8B 43 10 A8 01 75 61 48 89 74 24 38 48 8B 73 10 48 85 F6 74 4E 48 8B D6 48 8B CB E8 ?? ?? ?? ?? 48 8B 7E 10 33 D2 48 8B CF 48 8B 07 FF 50 10 4C 8B 16 48 8D 4B 60 4C 8B 4E 08 48 8B D6 48 8B 06 49 83 E1 FE 4C 8B 40 08 49 83 E0 FE 4D 2B C8 4D 89 14 31 4C 8B 06 48 8B 46 08 49 89 40 08 E8 ?? ?? ?? ?? 48 8B 74 24 38 48 8B 4C 24 30 48 85 C9 74 05 E8 ?? ?? ?? ?? 48 85 FF 75 3B 33 D2 48 8D 8B 80 00 00 00 E8 ?? ?? ?? ?? 83 F8 01 74 46 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? 48 8B 7C 24 40 48 8B 5C 24 48 48 83 C4 20 5D E9 ?? ?? ?? ?? 4C 8B 83 98 00 00 00 48 8B CF 48 8B 93 90 00 00 00 48 89 BB 88 00 00 00 48 8B 07 FF 50 08 48 8B 7C 24 40 48 8B 5C 24 48 48 83 C4 20 5D C3";
const READING: usize = 0x80;
const REQUEST: usize = 0x88;
const UNPACKER: usize = 0x90;
const BUFFERS: usize = 0x98;
/// `(archive, request)`: a request is over. Checks that it is the one being read, starts the next one and lets go of it.
const OVER: &str = "48 89 5C 24 08 48 89 74 24 10 57 48 83 EC 20 48 8B 59 60 48 8D 42 08 33 F6 48 8B FA 48 85 D2 48 0F 44 C6 48 3B 83 88 00 00 00 74 19 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8D 8B 80 00 00 00 48 89 B3 88 00 00 00 33 D2 E8 ?? ?? ?? ?? 83 F8 01 74 19 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B CB E8 ?? ?? ?? ?? 48 8B 47 10 48 8D 4F 10 48 8B 5C 24 30 48 8B 74 24 38 48 83 C4 20 5F 48 FF 20";
const OVER_NEXT: usize = 128;
const ARCHIVE_QUEUE: usize = 0x60;
/// In a request, what `REQUEST` has the address of.
const IN_REQUEST: usize = 8;
/// The same once more, written out where the last part of a file has been unpacked; the request is in `rbx`.
const OVER_IN_PLACE: &str = "48 8B 43 30 48 85 DB 48 8B 78 60 48 8D 43 08 49 0F 44 C6 48 3B 87 88 00 00 00 74 19 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 33 D2 4C 89 B7 88 00 00 00 48 8D 8F 80 00 00 00 E8 ?? ?? ?? ?? 83 F8 01 74 19 41 B8 ?? ?? ?? ?? 48 8D 15 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B CF E8 ?? ?? ?? ?? 48 8B 43 10 48 8D 4B 10 FF 10";
const OVER_IN_PLACE_NEXT: usize = 112;
const OVER_IN_PLACE_BYTES: u8 = 122;

type RunFn = unsafe extern "system" fn(*mut c_void, usize) -> u32;
type WakeFn = unsafe extern "system" fn(usize);
type WaitFn = unsafe extern "system" fn(*mut c_void, u32) -> u32;
type JobFn = unsafe extern "system" fn(*mut c_void);
type LoadFn = unsafe extern "system" fn(usize) -> u32;
type LookUpFn = unsafe extern "system" fn(usize, u32, u8, *mut u32, *mut u32, *mut u32, *mut u64) -> u32;
type NextFn = unsafe extern "system" fn(usize);
type OverFn = unsafe extern "system" fn(usize, usize);

/// Offsets of what this needs of the game.
#[derive(Debug, PartialEq, Eq)]
struct Places {
    count: usize,
    work: usize,
    run: usize,
    wake: usize,
    /// The jobs that read a file.
    reads: [usize; 2],
    load: usize,
    open: usize,
    archives_lock: usize,
    look_up: usize,
    next: usize,
    over: usize,
    over_in_place: usize,
}

fn find(game: &Game) -> Result<Places, &'static str> {
    let name: Vec<u8> = NAME.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let named = |at: &usize| game.target(at + CREATE_NAME).is_some_and(|to| game.has_data(to, &name));
    let creates: Vec<usize> = game.find_all(CREATE).into_iter().filter(named).collect();
    let [create] = creates[..] else {
        return Err("the thread that loads");
    };
    let run = game.find(RUN).ok_or("what the thread that loads does")?;
    if game
        .find(START_THREAD)
        .and_then(|at| game.target(at + START_THREAD_RUN))
        != Some(run)
    {
        return Err("the start of the thread that loads");
    }
    game.find(THREAD_START).ok_or("the start of a thread")?;
    let load = game.find(LOAD).ok_or("the loading of a file")?;
    let calls_load = |f: usize| (f..f + CALLS_LOAD).any(|at| game.call(at) == Some(load));
    let reads: Vec<usize> = game
        .find_all(JOB)
        .into_iter()
        .filter(|at| game.target(at + JOB_FOR).is_some_and(calls_load))
        .collect();
    let open = game.find(OPEN).ok_or("the opening of a file")?;
    let over = game.find(OVER).ok_or("the end of a file")?;
    let over_in_place = game.find(OVER_IN_PLACE).ok_or("the end of the unpacking")?;
    let next = game.find(NEXT).ok_or("the start of the next file")?;
    if game.target(over + OVER_NEXT) != Some(next) || game.target(over_in_place + OVER_IN_PLACE_NEXT) != Some(next) {
        return Err("the way from one file to the next");
    }
    game.find(MAKE_LANE).ok_or("what a file is unpacked with")?;
    Ok(Places {
        count: create + CREATE_COUNT,
        work: game
            .target(create + CREATE_WORK)
            .ok_or("the work of the thread that loads")?,
        run,
        wake: game.find(WAKE).ok_or("the waking of the threads that load")?,
        reads: reads.try_into().map_err(|_| "the jobs that read files")?,
        load,
        open,
        archives_lock: game.target(open + OPEN_LOCK).ok_or("the lock of the archives")?,
        look_up: game.target(open + OPEN_LOOK_UP).ok_or("the look-up of files")?,
        next,
        over,
        over_in_place,
    })
}

/// The interceptions, and the addresses of the rest.
struct Loading {
    run: GenericDetour<RunFn>,
    wake: GenericDetour<WakeFn>,
    load: GenericDetour<LoadFn>,
    next: GenericDetour<NextFn>,
    over: GenericDetour<OverFn>,
    work: usize,
    reads: [usize; 2],
    open: usize,
    archives_lock: usize,
    look_up: LookUpFn,
    lanes: Mutex<Lanes>,
    /// The threads that load and have nothing to do.
    idle: Mutex<Vec<usize>>,
}

static LOADING: OnceLock<Loading> = OnceLock::new();
static TURNS: Turns = Turns::new();

thread_local! {
    /// The turn of the job this thread is at.
    static TURN: Cell<Option<Turn>> = const { Cell::new(None) };
}

/// Has the game load several files at once. To be called before the game's own code runs.
pub fn install(game: &Game) -> Result<(), String> {
    install_with(
        game,
        LANES_PER_THREAD * available_parallelism().map_err(|e| e.to_string())?.get(),
    )
}

fn install_with(game: &Game, lanes: usize) -> Result<(), String> {
    let p = find(game).map_err(|what| format!("{what} not found in this version of the game"))?;
    let at = |offset: usize| game.base + offset;
    let text = |e: retour::Error| e.to_string();
    unsafe {
        let loading = Loading {
            run: GenericDetour::new(std::mem::transmute::<usize, RunFn>(at(p.run)), on_run as RunFn).map_err(text)?,
            wake: GenericDetour::new(std::mem::transmute::<usize, WakeFn>(at(p.wake)), on_wake as WakeFn)
                .map_err(text)?,
            load: GenericDetour::new(std::mem::transmute::<usize, LoadFn>(at(p.load)), on_load as LoadFn)
                .map_err(text)?,
            next: GenericDetour::new(std::mem::transmute::<usize, NextFn>(at(p.next)), on_next as NextFn)
                .map_err(text)?,
            over: GenericDetour::new(std::mem::transmute::<usize, OverFn>(at(p.over)), on_over as OverFn)
                .map_err(text)?,
            work: at(p.work),
            reads: p.reads.map(at),
            open: at(p.open),
            archives_lock: at(p.archives_lock),
            look_up: std::mem::transmute::<usize, LookUpFn>(at(p.look_up)),
            lanes: Mutex::new(Lanes::new(lanes)),
            idle: Mutex::new(Vec::new()),
        };
        let loading = LOADING.get_or_init(|| loading);
        // Each step is complete without the ones after it: with one thread the game has one request at a time.
        patch(at(p.over_in_place), &call_over(p.over_in_place, p.over))?;
        loading
            .over
            .enable()
            .and_then(|()| loading.next.enable())
            .map_err(text)?;
        loading
            .load
            .enable()
            .and_then(|()| loading.run.enable())
            .and_then(|()| loading.wake.enable())
            .map_err(text)?;
        patch(at(p.count), &(LOADERS as u32).to_le_bytes())
    }
}

/// `over(archive, request)`, for the place where the game has it written out, and on to what comes after.
fn call_over(place: usize, over: usize) -> [u8; 14] {
    // mov rcx, [rbx + 0x30]; mov rdx, rbx; call over; jmp to the end of the place
    #[rustfmt::skip]
    let mut code = [0x48, 0x8B, 0x4B, 0x30, 0x48, 0x8B, 0xD3, 0xE8, 0, 0, 0, 0, 0xEB, OVER_IN_PLACE_BYTES - 14];
    code[8..12].copy_from_slice(&(over as i32 - (place as i32 + 12)).to_le_bytes());
    code
}

/// Writes over code of the game's.
unsafe fn patch(at: usize, code: &[u8]) -> Result<(), String> {
    let (to, mut was) = (at as *mut u8, 0);
    unsafe {
        if VirtualProtect(to.cast(), code.len(), PAGE_EXECUTE_READWRITE, &mut was) == 0 {
            return Err("the game's code cannot be changed".into());
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), to, code.len());
        VirtualProtect(to.cast(), code.len(), was, &mut was);
        FlushInstructionCache(GetCurrentProcess(), to.cast(), code.len());
    }
    Ok(())
}

unsafe fn at<T: Copy>(address: usize) -> T {
    unsafe { *(address as *const T) }
}

unsafe fn put<T>(address: usize, value: T) {
    unsafe { *(address as *mut T) = value };
}

/// Method `slot` of an object.
unsafe fn method(object: usize, slot: usize) -> usize {
    unsafe { at::<usize>(at::<usize>(object) + 8 * slot) }
}

/// Does `f` while holding a lock of the game's.
unsafe fn locked<R>(lock: usize, f: impl FnOnce() -> R) -> R {
    let lock = lock as *mut CRITICAL_SECTION;
    unsafe { EnterCriticalSection(lock) };
    let r = f();
    unsafe { LeaveCriticalSection(lock) };
    r
}

// ---- the threads that load ----

struct Job {
    run: usize,
    with: *mut c_void,
}

/// Takes a job out of the list it is in. A link has the address of the link before and that of the job after; the last
/// bit of the latter tells the end of the list from a job.
unsafe fn unlink(job: usize) {
    unsafe {
        let (before, after) = (at::<usize>(job), at::<usize>(job + 8));
        let link = job - (at::<usize>(before + 8) & !1);
        put((after & !1) + link, before);
        put(before + 8, after);
        put(job, job);
        put(job + 8, job | 1);
    }
}

unsafe fn first_job(work: usize) -> Option<usize> {
    unsafe {
        if at::<u32>(work + PAUSED) != 0 {
            return None;
        }
        (0..LISTS)
            .map(|i| at::<usize>(work + FIRST_JOBS + LIST * i))
            .find(|job| *job != 0 && job & 1 == 0)
    }
}

/// The next job for a thread, known by its own address. Without one it is idle, from this same moment on: no new job
/// can come in between.
unsafe fn next_job(game: &Loading, thread: usize) -> Option<Job> {
    unsafe {
        locked(game.work + JOBS_LOCK, || {
            game.idle().retain(|t| *t != thread);
            let Some(job) = first_job(game.work) else {
                game.idle().push(thread);
                return None;
            };
            unlink(job);
            if first_job(game.work).is_some() {
                wake_one(game);
            }
            Some(Job {
                run: at(job + 0x10),
                with: at(job + 0x18),
            })
        })
    }
}

/// Wakes a thread that has nothing to do. If all have, they look for the next job when they are done. To be called with
/// `JOBS_LOCK` held.
unsafe fn wake_one(game: &Loading) {
    let idle = game.idle().pop();
    if let Some(thread) = idle {
        unsafe { std::mem::transmute::<usize, WakeFn>(method(thread, END_WAIT))(thread) };
    }
}

unsafe extern "system" fn on_wake(work: usize) {
    let Some(game) = LOADING.get() else { return }; // cannot happen: it is stored before it is enabled
    unsafe {
        if work == game.work {
            wake_one(game)
        } else {
            game.wake.call(work)
        }
    }
}

unsafe extern "system" fn on_run(waits: *mut c_void, work: usize) -> u32 {
    let Some(game) = LOADING.get() else { return 0 }; // cannot happen: it is stored before it is enabled
    if work != game.work {
        return unsafe { game.run.call(waits, work) };
    }
    let wait: WaitFn = unsafe { std::mem::transmute(method(waits as usize, WAIT)) };
    let thread = waits as usize - THREAD_WAITS_AT;
    let mut go_on = true;
    loop {
        while let Some((job, turn)) = TURNS.take(
            || unsafe { next_job(game, thread) },
            |job| game.reads.contains(&job.run),
        ) {
            TURN.set(Some(turn));
            unsafe { std::mem::transmute::<usize, JobFn>(job.run)(job.with) };
            TURN.set(None);
            TURNS.finish(turn);
        }
        if !go_on {
            return 0;
        }
        go_on = unsafe { wait(waits, u32::MAX) } != 0;
    }
}

/// What the file a job is about to read is known by: its number in the archive, or what the job calls it.
unsafe fn file(game: &Loading, job: usize) -> File {
    unsafe {
        let archive: usize = at(job + LOAD_ARCHIVE);
        let (id, stream) = (at::<u32>(job + LOAD_FILE), at::<u8>(job + LOAD_STREAM));
        let (mut number, mut size, mut packed, mut place) = (0, 0, 0, 0);
        let found = method(archive, ARCHIVE_OPEN / 8) == game.open
            && locked(game.archives_lock, || {
                (game.look_up)(
                    at(archive + ARCHIVE_INDEX),
                    id,
                    stream,
                    &mut number,
                    &mut size,
                    &mut packed,
                    &mut place,
                )
            }) != 0;
        (
            archive,
            if found {
                u64::from(number)
            } else {
                1 << 63 | u64::from(id) << 8 | u64::from(stream)
            },
        )
    }
}

unsafe extern "system" fn on_load(job: usize) -> u32 {
    let Some(game) = LOADING.get() else { return 0 }; // cannot happen: it is stored before it is enabled
    let file = unsafe { file(game, job) };
    TURNS.open(file);
    let r = unsafe { game.load.call(job) };
    TURNS.close(file);
    // Now the job tells whoever asked for the file. The game itself also reads a few without these threads.
    if let Some(turn) = TURN.get() {
        TURNS.wait(turn);
    }
    r
}

// ---- the files of an archive ----

impl Loading {
    // Neither is ever held while the game's code runs: that can come back here.

    fn lanes(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn idle(&self) -> MutexGuard<'_, Vec<usize>> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }
}

unsafe fn put_lane(queue: usize, lane: Lane) {
    unsafe {
        put(queue + UNPACKER, lane.unpacker);
        put(queue + BUFFERS, lane.buffers);
    }
}

/// Starts as many requests as there are lanes. To the game none is ever being read when it looks: the queue only has
/// one while it is started, and again when it is over.
unsafe extern "system" fn on_next(queue: usize) {
    let Some(game) = LOADING.get() else { return }; // cannot happen: it is stored before it is enabled
    unsafe {
        loop {
            let own = Lane {
                unpacker: at(queue + UNPACKER),
                buffers: at(queue + BUFFERS),
            };
            let taken = game.lanes().take(queue, own);
            let Some((i, lane)) = taken else { return };
            put_lane(queue, lane);
            // It can come back here, when the request fails at once.
            game.next.call(queue);
            put_lane(queue, own);
            let request: usize = at(queue + REQUEST);
            game.lanes().started(queue, i, request);
            put(queue + REQUEST, 0usize);
            put(queue + READING, 0u32);
            if request == 0 {
                return;
            }
        }
    }
}

unsafe extern "system" fn on_over(archive: usize, request: usize) {
    let Some(game) = LOADING.get() else { return }; // cannot happen: it is stored before it is enabled
    unsafe {
        let queue: usize = at(archive + ARCHIVE_QUEUE);
        let own = game.lanes().over(queue, request + IN_REQUEST);
        if let Some(own) = own {
            put_lane(queue, own);
            put(queue + REQUEST, request + IN_REQUEST);
            put(queue + READING, 1u32);
        }
        game.over.call(archive, request);
    }
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
