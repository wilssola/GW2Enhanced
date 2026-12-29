use super::*;
use crate::game::tests::{KNOWN_BUILD, LINKED_FOR, exe, made_of, with_the_file};
use gw2enhanced_core::Module;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File as DiskFile;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, mpsc};
use std::time::{Duration, Instant};

use retour::RawDetour;
use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus};
use windows_sys::Win32::System::LibraryLoader::{
    DONT_RESOLVE_DLL_REFERENCES, GetModuleHandleW, GetProcAddress, LoadLibraryExW,
};
use windows_sys::Win32::System::Memory::PAGE_READWRITE;
use windows_sys::Win32::System::Threading::InitializeCriticalSection;

/// In the known build.
const PLACES: Places = Places {
    count: 0xe3ed42,
    work: 0x2832e40,
    run: 0xe3f400,
    wake: 0xe3f380,
    reads: [0xd91f60, 0xd91fa0],
    load: 0xd93d20,
    open: 0xdcdf50,
    archives_lock: 0x281ba00,
    look_up: 0x157cf90,
    next: 0xdcf160,
    over: 0xdccdd0,
    over_in_place: 0xdcc007,
};

#[test]
fn everything_is_found_in_the_game() {
    with_the_file(|game, known| {
        let start = Instant::now();
        let found = find(game).expect("a new build?");
        println!("found in {:.0} ms", start.elapsed().as_secs_f32() * 1000.0);
        assert!(!known || found == PLACES, "{found:x?}");
    });
}

#[test]
fn a_program_that_loads_otherwise_is_left_alone() {
    assert!(find(&made_of(&[0; 0x1000], &[])).is_err());
}

#[test]
fn the_end_of_a_file_is_a_call_and_a_jump_over_the_rest() {
    let code = call_over(0x1007, 0x500);
    let end = |operand: usize, size: usize| 0x1007 + operand + size;
    assert_eq!(
        i32::from_le_bytes(code[8..12].try_into().unwrap()),
        0x500 - end(8, 4) as i32
    );
    assert_eq!(
        end(13, 1) + usize::from(code[13]),
        0x1007 + usize::from(OVER_IN_PLACE_BYTES)
    );
}

// ---- the game's own code, run without the game ----

/// Other functions of the game's this takes the place of, or calls (in the known build).
const ALLOCATE: usize = 0x9d2070;
const DEALLOCATE: usize = 0x9d1900;
const FAILED_CHECK: usize = 0x9e0210;
const MAKE_EVENT: usize = 0x9d0920;
const POST_JOB: usize = 0xe3ee50;
const PAUSE_JOBS: usize = 0xe3f150;
const RESUME_JOBS: usize = 0xe3f190;
const QUEUE_REQUEST: usize = 0xdce4d0;
const READ_DONE: usize = 0xdcb8f0;
const ARCHIVE_READ: usize = 0xdcb200;
const ISSUE: usize = 0x9d69c0;
const REQUEST_TABLES: [usize; 3] = [0x20cc248, 0x20cc270, 0x20cc298];

const LANES: usize = 4;

type AllocateFn = unsafe extern "system" fn(u32, usize) -> usize;
type EventFn = unsafe extern "system" fn(usize, u32, u32, usize) -> usize;
type PostFn = unsafe extern "system" fn(usize, usize, u32);
type QueueFn = unsafe extern "system" fn(usize, usize);
type ReadDoneFn = unsafe extern "system" fn(usize, u32, usize, u32);

/// Memory for good, all zero.
fn memory(bytes: usize) -> usize {
    Box::leak(vec![0u128; bytes.div_ceil(16)].into_boxed_slice()).as_mut_ptr() as usize
}

unsafe extern "system" fn allocate(_kind: u32, bytes: usize) -> usize {
    memory(bytes)
}

unsafe extern "system" fn deallocate(_at: usize) {}

unsafe extern "system" fn failed_check(what: *const std::ffi::c_char, _file: usize, line: u32) {
    println!(
        "the game's own check failed: {} (line {line})",
        unsafe { std::ffi::CStr::from_ptr(what) }.to_string_lossy()
    );
    std::process::abort();
}

/// Makes the program's pointers to itself right for where it is: loaded this way, Wine leaves them as they are in the
/// file.
unsafe fn relocate(base: usize, pe: usize) {
    unsafe {
        let (mut block, moved) = (base + at::<u32>(pe + 0xb0) as usize, base.wrapping_sub(LINKED_FOR));
        let (end, mut was) = (block + at::<u32>(pe + 0xb4) as usize, 0);
        if at::<usize>(base + REQUEST_TABLES[0]) == base + 0xdcd990 {
            return;
        }
        while block < end {
            let (page, bytes) = (base + at::<u32>(block) as usize, at::<u32>(block + 4) as usize);
            VirtualProtect(page as *const _, 0x1008, PAGE_EXECUTE_READWRITE, &mut was);
            for entry in (block + 8..block + bytes)
                .step_by(2)
                .map(|e| at::<u16>(e))
                .filter(|e| e >> 12 == 10)
            {
                let pointer = (page + usize::from(entry & 0xfff)) as *mut usize;
                pointer.write_unaligned(pointer.read_unaligned().wrapping_add(moved));
            }
            block += bytes;
        }
    }
}

/// The game's program as Windows loads it, with what it needs of Windows and without having run.
unsafe fn load_game(path: &std::path::Path) -> Game<'static> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let base = LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
        assert!(base != 0, "the program is not loaded");
        let pe = base + at::<u32>(base + 0x3c) as usize;
        let mut library = base + at::<u32>(pe + 0x90) as usize;
        let (kernel, mut was) = (GetModuleHandleW(windows_sys::w!("kernel32.dll")), 0);
        while at::<u32>(library + 12) != 0 {
            let name = std::ffi::CStr::from_ptr((base + at::<u32>(library + 12) as usize) as *const _);
            let (names, slots) = (
                base + at::<u32>(library) as usize,
                base + at::<u32>(library + 16) as usize,
            );
            for i in (0..)
                .take_while(|i| at::<usize>(names + 8 * i) != 0)
                .filter(|_| name.to_bytes().eq_ignore_ascii_case(b"kernel32.dll"))
            {
                if let Some(f) = GetProcAddress(kernel, (base + at::<usize>(names + 8 * i) + 2) as *const u8) {
                    VirtualProtect((slots + 8 * i) as *const _, 8, PAGE_READWRITE, &mut was);
                    put(slots + 8 * i, f as usize);
                }
            }
            library += 20;
        }
        relocate(base, pe);
        for (place, with) in [
            (ALLOCATE, allocate as AllocateFn as usize),
            (DEALLOCATE, deallocate as *const () as usize),
            (FAILED_CHECK, failed_check as *const () as usize),
        ] {
            let detour = Box::leak(Box::new(
                RawDetour::new((base + place) as *const (), with as *const ()).unwrap(),
            ));
            detour.enable().unwrap();
        }
        InitializeCriticalSection((base + PLACES.archives_lock) as *mut _);
        Game::new(base, Module::from_memory(base).expect("a program"))
    }
}

/// An empty list of the game's at `list`.
unsafe fn empty_list(list: usize) {
    unsafe {
        put(list + 8, list + 8);
        put(list + 16, (list + 8) | 1);
    }
}

/// Counts what goes on at the same time.
#[derive(Default)]
struct Most {
    now: Mutex<HashSet<usize>>,
    most: AtomicUsize,
}

impl Most {
    fn enter(&self, what: usize) -> bool {
        let mut now = self.now.lock().unwrap();
        let new = now.insert(what);
        self.most.fetch_max(now.len(), SeqCst);
        new
    }

    fn leave(&self, what: usize) {
        self.now.lock().unwrap().remove(&what);
    }
}

// The disk.

struct Read1 {
    request: usize,
    number: u32,
    from: u64,
    to: usize,
    bytes: u32,
}

#[repr(C)]
struct Disk {
    /// First, as the game expects of an object.
    table: usize,
    reads: AtomicU32,
    line: mpsc::Sender<Read1>,
    requests: Most,
}

unsafe extern "system" fn disk_read(
    disk: *const Disk,
    from: u64,
    bytes: u32,
    to: usize,
    request: usize,
    number: *mut u32,
) {
    let disk = unsafe { &*disk };
    disk.requests.enter(request);
    let n = disk.reads.fetch_add(1, SeqCst) + 1;
    unsafe { *number = n };
    disk.line
        .send(Read1 {
            request,
            number: n,
            from,
            to,
            bytes,
        })
        .unwrap();
}

/// One file as it comes out: its parts, and a word when it is over.
struct Unpacked {
    disk: *const Disk,
    request: usize,
    bytes: Vec<u8>,
    over: mpsc::Sender<()>,
}

const LAST_PART: u32 = 2;

unsafe extern "system" fn on_part(
    data: *const u8,
    bytes: u32,
    offset: u32,
    _total: u32,
    flags: u32,
    to: *mut Unpacked,
) -> u32 {
    let to = unsafe { &mut *to };
    assert_eq!(to.bytes.len(), offset as usize, "the parts come in order");
    to.bytes
        .extend_from_slice(unsafe { std::slice::from_raw_parts(data, bytes as usize) });
    if flags & LAST_PART != 0 {
        unsafe { &*to.disk }.requests.leave(to.request);
    }
    0
}

unsafe extern "system" fn on_unpacked(to: *mut Unpacked) {
    let to = unsafe { &*to };
    to.over.send(()).unwrap();
}

#[derive(Clone, Copy)]
struct Entry {
    number: u32,
    bytes: u32,
}

/// Has the game read and unpack files of its archive. What they are, how many were read at once and how long it took.
unsafe fn unpack(base: usize, archive: usize, disk: *const Disk, entries: &[Entry]) -> (Vec<Vec<u8>>, usize, Duration) {
    unsafe {
        let make_event: EventFn = std::mem::transmute(base + MAKE_EVENT);
        let queue: QueueFn = std::mem::transmute(base + QUEUE_REQUEST);
        let (over, all_over) = mpsc::channel();
        (*disk).requests.most.store(0, SeqCst);
        let start = Instant::now();
        let files: Vec<*mut Unpacked> = entries
            .iter()
            .map(|e| {
                let r = memory(0x110);
                let file = Box::into_raw(Box::new(Unpacked {
                    disk,
                    request: r,
                    bytes: Vec::new(),
                    over: over.clone(),
                }));
                for (i, table) in REQUEST_TABLES.iter().enumerate() {
                    put(r + 8 * i, base + table);
                }
                put(r + 0x18, 1000u32); // references: it is never let go of
                put(r + 0x30, archive);
                put(r + 0x40, e.number);
                put(r + 0x44, e.bytes);
                put(r + 0x48, 8u32); // bytes before the packed ones
                put(r + 0x50, on_part as *const () as usize);
                put(r + 0x58, on_unpacked as *const () as usize);
                put(r + 0x60, file);
                put(r + 0xa4, 4u32);
                put(r + 0xb4, 1u32);
                put(r + 0xd0, 1u32);
                put(r + 0xf4, e.bytes);
                make_event(r + 0xc0, 0, 0, 0);
                make_event(r + 0xd8, 1, 1, 0);
                locked(base + PLACES.archives_lock, || queue(archive, r));
                file
            })
            .collect();
        for _ in &files {
            all_over
                .recv_timeout(Duration::from_secs(60))
                .expect("a file never came");
        }
        let took = start.elapsed();
        let read = files
            .into_iter()
            .map(|f| {
                assert_eq!(at::<u32>((*f).request + 0xa4) & 3, 0, "the game found the file bad");
                std::mem::take(&mut (*f).bytes)
            })
            .collect();
        (read, (*disk).requests.most.load(SeqCst), took)
    }
}

/// Packed files all over the archive, and the index they are in.
fn packed_files(archive: &mut DiskFile, how_many: usize) -> (Vec<u8>, Vec<Entry>) {
    let mut head = [0; 40];
    archive.read_exact(&mut head).unwrap();
    archive
        .seek(SeekFrom::Start(u64::from_le_bytes(head[24..32].try_into().unwrap())))
        .unwrap();
    let mut index = vec![0; u32::from_le_bytes(head[32..36].try_into().unwrap()) as usize];
    archive.read_exact(&mut index).unwrap();
    let packed: Vec<Entry> = index
        .as_chunks::<24>()
        .0
        .iter()
        .enumerate()
        .skip(16)
        .filter(|(_, e)| e[12] == 8 && e[14] & 1 == 1)
        .map(|(i, e)| Entry {
            number: i as u32,
            bytes: u32::from_le_bytes(e[8..12].try_into().unwrap()),
        })
        .filter(|e| (1000..1_000_000).contains(&e.bytes))
        .collect();
    let step = packed.len() / how_many;
    (index, packed.into_iter().step_by(step).take(how_many).collect())
}

unsafe fn files_are_unpacked_side_by_side(game: &Game, archive_file: &std::path::Path) {
    let base = game.base;
    let mut dat = DiskFile::open(archive_file).expect("Gw2.dat");
    let (index, entries) = packed_files(&mut dat, 300);
    let (line, reads) = mpsc::channel::<Read1>();
    let (dat, reads) = (Arc::new(dat), Arc::new(Mutex::new(reads)));
    for _ in 0..6 {
        let (dat, reads) = (dat.clone(), reads.clone());
        std::thread::spawn(move || {
            loop {
                let next = reads.lock().unwrap().recv();
                let Ok(r) = next else { return };
                let to = unsafe { std::slice::from_raw_parts_mut(r.to as *mut u8, r.bytes as usize) };
                let mut done = 0;
                while done < to.len() {
                    done += dat
                        .seek_read(&mut to[done..], r.from + done as u64)
                        .expect("Gw2.dat is read");
                }
                unsafe {
                    std::mem::transmute::<usize, ReadDoneFn>(base + READ_DONE)(r.request, r.number, r.to, r.bytes)
                };
            }
        });
    }
    unsafe {
        let table = memory(0x100);
        put(table + 0x30, disk_read as *const () as usize);
        let disk = Box::into_raw(Box::new(Disk {
            table,
            reads: AtomicU32::new(0),
            line,
            requests: Most::default(),
        }));
        assert_eq!((*disk).table, at::<usize>(disk as usize), "the table comes first");
        let (archive, queue, contents) = (memory(0x80), memory(0xa0), memory(0x2a0));
        put(contents + 0x1e8, index.as_ptr());
        put(contents + 0x1f4, (index.len() / 24) as u32);
        put(contents + 0x248, base + ARCHIVE_READ);
        put(contents + 0x290, archive);
        put(archive + 0x18, contents);
        put(archive + 0x30, disk);
        put(archive + ARCHIVE_QUEUE, queue);
        empty_list(queue);
        InitializeCriticalSection((queue + 0x20) as *mut _);
        let own = Lane::new();
        put_lane(queue, own);

        // Twice, so both have the files in memory.
        unpack(base, archive, disk, &entries);
        let (before, most_before, took_before) = unpack(base, archive, disk, &entries);
        assert_eq!(most_before, 1, "this is what makes the game slow");
        install_with(game, LANES).expect("installed");
        let (after, most_after, took_after) = unpack(base, archive, disk, &entries);
        println!(
            "loading: {} files, {} MB: {took_before:.0?} one at a time, {took_after:.0?} {most_after} at a time",
            entries.len(),
            before.iter().map(Vec::len).sum::<usize>() >> 20
        );
        assert!(before.iter().all(|f| !f.is_empty()));
        assert!(before == after, "the files are the same");
        assert_eq!(most_after, LANES);
        assert_eq!(
            (at::<usize>(queue + UNPACKER), at::<usize>(queue + BUFFERS)),
            (own.unpacker, own.buffers),
            "the archive has its own back"
        );
        assert_eq!((at::<usize>(queue + REQUEST), at::<u32>(queue + READING)), (0, 0));
    }
}

// The threads that load.

/// Like a thread of the game's: it has its methods, and at `THREAD_WAITS_AT` those of the part that waits.
#[repr(C)]
struct Loader {
    table: usize,
    waits: usize,
    awake: Mutex<bool>,
    woken: Condvar,
    stop: AtomicBool,
}

/// In the place of the methods nobody should call, as when one part is taken for the other.
unsafe extern "system" fn another_method() {
    println!("a method that is not the one was called");
    std::process::abort();
}

unsafe extern "system" fn loader_wait(waits: usize, _ms: u32) -> u32 {
    let l = unsafe { &*((waits - THREAD_WAITS_AT) as *const Loader) };
    *l.woken.wait_while(l.awake.lock().unwrap(), |awake| !*awake).unwrap() = false;
    u32::from(!l.stop.load(SeqCst))
}

unsafe extern "system" fn loader_wake(l: *const Loader) {
    let l = unsafe { &*l };
    *l.awake.lock().unwrap() = true;
    l.woken.notify_one();
}

static OPEN_FILES: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);
static MOST_OPEN: AtomicUsize = AtomicUsize::new(0);
static HANDED_OVER: Mutex<Vec<u32>> = Mutex::new(Vec::new());

type PartFn = unsafe extern "system" fn(*const u8, u32, u32, u32, u32, usize) -> u32;
type DoneFn = unsafe extern "system" fn(usize);

/// An archive that takes longer for some files, and refuses to open one twice as the game's does.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn slow_open(
    _: usize,
    id: u32,
    _stream: u8,
    _from: u32,
    bytes: u32,
    part: PartFn,
    done: DoneFn,
    job: usize,
    _raw: u32,
    bad: *mut u32,
) -> u32 {
    let mut open = OPEN_FILES.lock().unwrap();
    let open = open.get_or_insert_default();
    if open.insert(id, bytes).is_some() {
        unsafe { *bad = 8 };
        return 0;
    }
    MOST_OPEN.fetch_max(open.len(), SeqCst);
    unsafe { *bad = 0 };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(u64::from(9 - id % 10)));
        let data = vec![id as u8; bytes as usize];
        unsafe {
            part(data.as_ptr(), bytes, 0, bytes, 0, job);
            done(job);
        }
    });
    1
}

unsafe extern "system" fn slow_close(_: usize, id: u32, _stream: u8, _good: usize) -> u32 {
    OPEN_FILES.lock().unwrap().as_mut().unwrap().remove(&id);
    1
}

const JOB_NUMBER: usize = 0x90;

/// The last thing a job does is to let go of itself.
unsafe extern "system" fn job_released(job: usize) {
    HANDED_OVER.lock().unwrap().push(unsafe { at::<u32>(job + JOB_NUMBER) });
}

unsafe extern "system" fn another_job(job: usize) {
    assert!(
        OPEN_FILES.lock().unwrap().as_ref().is_none_or(HashMap::is_empty),
        "it is alone"
    );
    unsafe { job_released(job) };
}

fn until_handed_over(jobs: u32) {
    let start = Instant::now();
    while HANDED_OVER.lock().unwrap().len() < jobs as usize {
        assert!(start.elapsed() < Duration::from_secs(30), "the jobs are stuck");
        std::thread::sleep(Duration::from_millis(5));
    }
}

unsafe fn jobs_overlap_in_the_games_threads(base: usize) {
    const JOBS: u32 = 200;
    const BYTES: u32 = 100;
    let work = base + PLACES.work;
    unsafe {
        assert_eq!(at::<u32>(base + PLACES.count) as usize, LOADERS);
        for i in 0..LISTS {
            empty_list(work + 8 + LIST * i);
        }
        InitializeCriticalSection((work + JOBS_LOCK) as *mut _);
        let [table, waits] = [
            (END_WAIT, loader_wake as *const () as usize),
            (WAIT, loader_wait as *const () as usize),
        ]
        .map(|(slot, with)| {
            let table = memory(0x80);
            (0..0x10).for_each(|i| {
                put(
                    table + 8 * i,
                    if i == slot {
                        with
                    } else {
                        another_method as *const () as usize
                    },
                )
            });
            table
        });
        let loaders: Vec<&'static Loader> = (0..LOADERS)
            .map(|_| {
                &*Box::leak(Box::new(Loader {
                    table,
                    waits,
                    awake: Mutex::new(false),
                    woken: Condvar::new(),
                    stop: AtomicBool::new(false),
                }))
            })
            .collect();
        let address = |l: &Loader| std::ptr::from_ref(l) as usize;
        assert!(
            loaders
                .iter()
                .all(|l| at::<usize>(address(l)) == table && at::<usize>(address(l) + THREAD_WAITS_AT) == waits)
        );
        put(work + 0xf0, loaders.as_ptr());
        put(work + 0xfc, loaders.len() as u32);
        let threads: Vec<_> = loaders
            .iter()
            .map(|l| {
                let l: &'static Loader = l;
                std::thread::spawn(move || {
                    std::mem::transmute::<usize, RunFn>(base + PLACES.run)(
                        (address(l) + THREAD_WAITS_AT) as *mut c_void,
                        work,
                    )
                })
            })
            .collect();

        let make_event: EventFn = std::mem::transmute(base + MAKE_EVENT);
        let post: PostFn = std::mem::transmute(base + POST_JOB);
        let (job_table, archive, archive_table) = (memory(0x40), memory(0x20), memory(0x100));
        put(job_table, job_released as *const () as usize);
        put(archive, archive_table);
        put(archive_table + 0xc8, slow_open as *const () as usize);
        put(archive_table + 0x78, slow_close as *const () as usize);
        let [pause, resume]: [WakeFn; 2] = [PAUSE_JOBS, RESUME_JOBS].map(|f| std::mem::transmute(base + f));
        let jobs: VecDeque<usize> = (0..JOBS)
            .map(|n| {
                let (job, reads) = (memory(0xa0), n % 50 != 30);
                put(job, job_table);
                put(job + JOB_NUMBER, n);
                put(job + 0x18, job + 0x18);
                put(job + 0x20, (job + 0x18) | 1);
                put(
                    job + 0x28,
                    if reads {
                        base + PLACES.reads[0]
                    } else {
                        another_job as *const () as usize
                    },
                );
                put(job + 0x30, job);
                put(job + 0x48, n % 17); // the file: the same ones again and again
                put(job + 0x50, memory(BYTES as usize));
                put(job + 0x5c, BYTES);
                put(job + 0x68, archive);
                make_event(job + 0x80, 0, 1, 0);
                // The second half all at once, and with it only one wake.
                if n == JOBS / 2 {
                    until_handed_over(JOBS / 2);
                    pause(work);
                }
                post(work, job + 0x18, 2);
                job
            })
            .collect();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            HANDED_OVER.lock().unwrap().len(),
            JOBS as usize / 2,
            "nothing is done meanwhile"
        );
        MOST_OPEN.store(0, SeqCst);
        resume(work);
        until_handed_over(JOBS);
        assert!(
            HANDED_OVER.lock().unwrap().iter().copied().eq(0..JOBS),
            "in the order they were asked for"
        );
        for (n, job) in jobs.iter().enumerate().filter(|(n, _)| n % 50 != 30) {
            assert_eq!(at::<u32>(job + 0x38), 1, "the game takes the file as loaded");
            let data = std::slice::from_raw_parts(at::<usize>(job + 0x50) as *const u8, BYTES as usize);
            assert!(data.iter().all(|b| *b == (n % 17) as u8));
        }
        let most = MOST_OPEN.load(SeqCst);
        println!("loading: {JOBS} jobs, {most} files open at once");
        assert!(most > LANES);
        for l in &loaders {
            l.stop.store(true, SeqCst);
            loader_wake(*l);
        }
        assert!(
            threads.into_iter().all(|t| t.join().unwrap() == 0),
            "they end when they are told to"
        );
    }
}

// The disk again, asked by the game's own code.

const FILE_HANDLE: usize = 8;
const READ_BYTES: u32 = 0x10000;

/// Has the game ask for parts all over the archive, and gets them the way it does. How long it took. Another `shift`,
/// other parts: those of before are in memory.
unsafe fn read_parts(issue: usize, file: usize, port: *mut c_void, dat: &DiskFile, parts: u64, shift: u64) -> Duration {
    unsafe {
        let issue: QueueFn = std::mem::transmute(issue);
        let step = (dat.metadata().unwrap().len() / (parts + 1)) & !0xfff;
        let start = Instant::now();
        let operations: HashMap<usize, (u64, usize)> = (0..parts)
            .map(|i| {
                let (operation, to, from) = (memory(0x90), memory(READ_BYTES as usize), i * step + shift);
                put(operation + 0x10, from);
                put(operation + 0x50, 2u32);
                put(operation + 0x70, to);
                put(operation + 0x84, READ_BYTES);
                issue(file, operation);
                (operation, (from, to))
            })
            .collect();
        let mut came = HashSet::new();
        for _ in 0..parts {
            let (mut bytes, mut key, mut operation) = (0, 0, std::ptr::null_mut());
            assert_ne!(
                GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut operation, 10_000),
                0,
                "a part never came"
            );
            assert_eq!((bytes, key), (READ_BYTES, file));
            assert!(came.insert(operation as usize), "each comes once");
        }
        let took = start.elapsed();
        let mut right = vec![0; READ_BYTES as usize];
        for (operation, (from, to)) in operations {
            assert!(came.contains(&operation));
            dat.seek_read(&mut right, from).unwrap();
            assert!(
                right == std::slice::from_raw_parts(to as *const u8, right.len()),
                "the part at {from:#x} is another"
            );
        }
        took
    }
}

unsafe fn parts_are_read_side_by_side(game: &Game, archive_file: &std::path::Path) {
    const PARTS: u64 = 300;
    let dat = DiskFile::open(archive_file).expect("Gw2.dat");
    let path: Vec<u16> = archive_file.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let handle = CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        );
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        let file = memory(0x2c0);
        put(file + FILE_HANDLE, handle);
        let port = CreateIoCompletionPort(handle, std::ptr::null_mut(), file, 1);
        assert!(!port.is_null());
        let issue = game.base + ISSUE;
        let other = u64::from(std::process::id()) * 0x1000 % (1 << 26);
        let before = read_parts(issue, file, port, &dat, PARTS, other);
        crate::reads::install_with(game, 2 * LANES).expect("installed");
        let after = read_parts(issue, file, port, &dat, PARTS, other + (1 << 27));
        println!("reads: {PARTS} parts in {before:.0?} as the game asks, {after:.0?} side by side");
    }
}

#[test]
fn the_games_own_code_loads_several_files_at_once() {
    let Some(exe) = exe() else {
        return eprintln!("skipped: no Gw2-64.exe (set GW2_EXE)");
    };
    let archive_file = exe.with_file_name("Gw2.dat");
    let program = std::fs::read(&exe).unwrap();
    if !archive_file.is_file() || Module::from_file_bytes(&program).map(|m| m.fingerprint()) != Some(KNOWN_BUILD) {
        return eprintln!("skipped: no Gw2.dat next to it, or another build than the one these addresses are of");
    }
    unsafe {
        let game = load_game(&exe);
        files_are_unpacked_side_by_side(&game, &archive_file);
        jobs_overlap_in_the_games_threads(game.base);
        parts_are_read_side_by_side(&game, &archive_file);
    }
}
