//! Shorter loading screens: the game loads several files at once instead of one at a time.
//!
//! It is in every package and off until the player turns it on in the overlay (`faster_loading` in
//! `GW2Enhanced\config.ini`), which counts from the next start on. No file of the game is changed, only its memory.
//! See `loading/README.md` for how it works.

mod files;
mod game;
mod lanes;
mod reads;
mod turns;

use std::sync::atomic::{AtomicBool, Ordering};

use gw2enhanced_core::registry::{self, State};
use gw2enhanced_core::settings;

use game::Game;

/// The name in the health registry.
pub const FEATURE: &str = "loading";

const KEY: &str = "faster_loading";
const COMMENT: &str = "Shorter loading screens, from the next start of the game (0 = off, the default)";

/// What the config said when the game started: it cannot be turned on or off while the game runs.
static AT_START: AtomicBool = AtomicBool::new(false);
/// What the player wants now.
static CHOSEN: AtomicBool = AtomicBool::new(false);

/// Off unless the shared config says otherwise.
fn wanted(config: &str) -> bool {
    settings::get(config, KEY)
        .and_then(|v| settings::parse_bool(&v))
        .unwrap_or(false)
}

/// Whether the player has it on, in use already or not (see [`waits_for_restart`]).
pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
}

/// The player turned it on or off in the overlay. A choice that could not be saved is not kept: the next start would not
/// know of it.
pub fn choose(on: bool) -> std::io::Result<()> {
    settings::save(KEY, if on { "1" } else { "0" }, Some(COMMENT))?;
    CHOSEN.store(on, Ordering::Relaxed);
    Ok(())
}

/// The choice differs from what this start of the game found.
pub fn waits_for_restart() -> bool {
    chosen() != AT_START.load(Ordering::Relaxed)
}

fn in_the_game() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Gw2-64.exe")))
}

/// To be called from `DllMain`, not from a thread: the game decides how many threads load its files as soon as its own
/// code runs, and the functions changed here must not be running yet. It loads no library and waits for nothing.
pub fn init() {
    if !in_the_game() {
        return;
    }
    let on = wanted(&settings::read());
    AT_START.store(on, Ordering::Relaxed);
    CHOSEN.store(on, Ordering::Relaxed);
    if !on {
        return;
    }
    let Some(game) = Game::current() else {
        return registry::report(FEATURE, "", State::Off("the game's code cannot be read".into()));
    };
    for (item, installed) in [("files", files::install(&game)), ("reads", reads::install(&game))] {
        registry::report(FEATURE, item, installed.map_or_else(State::Off, |()| State::Ok));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_until_turned_on() {
        assert!(!wanted(""));
        assert!(!wanted("ui_language=en\nfaster_loading=0\n"));
        assert!(!wanted("faster_loading=what\n"));
        assert!(wanted("faster_loading=1\n"));
        assert!(wanted("Faster_Loading = true\n"));
    }

    #[test]
    fn a_choice_is_saved_and_waits_for_the_next_start() {
        assert!(!chosen() && !waits_for_restart());
        choose(true).unwrap();
        assert!(chosen() && waits_for_restart());
        assert!(wanted(&settings::read()));
        choose(false).unwrap();
        assert!(!chosen() && !waits_for_restart());
        assert!(!wanted(&settings::read()));
    }

    #[test]
    fn another_program_is_left_alone() {
        init();
        assert_eq!(registry::feature_state(FEATURE), None);
    }
}
