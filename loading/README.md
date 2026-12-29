# Shorter loading screens

The game loads the files of a map one at a time, whatever the disk and the processor could do. With this it loads
twice as many at once as the processor has threads. It is part of `msimg32.dll` in every package, and no file of the
game is changed.

It is off by default. To turn it on, tick **Shorter loading screens** above the tabs of the overlay, then close the game
and open it again. The choice is saved as `faster_loading` in `GW2Enhanced\config.ini`.

## Measured

On one computer only: i7-7700 (4 cores, 8 threads), 16 GB of RAM, RTX 3060 Ti, NVMe drive, Linux with Proton (Wine
11), game build 211934. From the start to the end of the loading screen, with the same code in another DLL, not in this
mod:

| Map | The game as it is | With this |
|---|---|---|
| Wizard's Tower | 30 and 34 s | 12.1 to 12.9 s (3 loadings) |
| Lion's Arch | 10 and 12 s | 7.2 to 7.5 s (3 loadings) |

The times with this were taken with the launch option `-fps 177`, those of the game as it is without it. The option
raises the limit of 60 frames per second that the game has during a loading. On its own it did not make a loading
shorter, but with this it has not been measured without the option.

**It has not been run on Windows.** The one-file-at-a-time queue is the game's own, so it should help there too. The
reads (below) should make little difference there.

Some seconds stay as they are: at the start the game seems to wait for the server, and the end is work of its main
thread alone.

## How it works

| File | What it does |
|---|---|
| `src/files.rs` | The game asks for its files through one thread, `SerialLoader`, which waits for each to be read and unpacked. It gets 128 of these threads, and as many files are read and unpacked at once as there are lanes. For each new file one idle thread is woken instead of all. |
| `src/turns.rs` | Keeps the order: files are waited for side by side, but handed over to the rest of the game one at a time and in the order it asked for them, as it always was. A job that does not read a file runs alone. |
| `src/lanes.rs` | An archive has one unpacker and one pair of buffers, about 0.5 MB together. It gets two for every thread of the processor. |
| `src/reads.rs` | The game asks Windows for all parts of its files from one thread, without waiting for them. Wine only comes back when the part has been read, so there the disk had one read at a time. Two threads for every thread of the processor do the asking instead. |
| `src/game.rs` | Finds all of this by byte signatures, through `core`. |

Two things are different from the rest of the mod:

- **It starts in `DllMain`, under the loader lock.** The game decides how many threads load its files as soon as its own
  code runs, and the functions changed here must not be running yet, so it cannot wait for a thread. It loads no
  library and waits for nothing there. Finding everything took about 0.3 s, at each start of the game with it on.
- **It is all or nothing.** Every signature must be found, exactly once, before a byte is changed. The reads are
  separate from the rest.

## After a game patch

If a signature is no longer found, the game loads as it does without the mod, and the Health tab shows `loading / files`
or `loading / reads` as off, with what was not found.

```sh
GW2_EXE=<path of Gw2-64.exe> cargo test --release -p gw2loading -- --nocapture
```

`everything_is_found_in_the_game` tells whether the signatures still fit.
`the_games_own_code_loads_several_files_at_once` runs the game's own code for loading on the `Gw2.dat` next to it, and
compares every file with what the game gets without this. That one needs the build its addresses are of (`KNOWN_BUILD` in `src/game.rs`) and is skipped with
others: for a new build, update that and the addresses at the top of `src/files_tests.rs`.

Without the game both are skipped, as in CI.
