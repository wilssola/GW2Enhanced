//! Shorter loading screens: the game loads several files at once instead of one at a time.
//!
//! There is nothing to choose in the overlay. It is in every package and on by default; `faster_loading=0` in
//! `GW2Enhanced\config.ini` turns it off from the next start on. No file of the game is changed, only its memory.
//! See `loading/README.md` for how it works.

mod files;
mod game;
mod lanes;
mod reads;
mod turns;

use gw2enhanced_core::registry::{self, State};
use gw2enhanced_core::settings;

use game::Game;

/// The name in the health registry.
pub const FEATURE: &str = "loading";

/// On unless the shared config says otherwise.
fn wanted(config: &str) -> bool {
    settings::get(config, "faster_loading")
        .and_then(|v| settings::parse_bool(&v))
        .unwrap_or(true)
}

fn in_the_game() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Gw2-64.exe")))
}

/// To be called from `DllMain`, not from a thread: the game decides how many threads load its files as soon as its own
/// code runs, and the functions changed here must not be running yet. It loads no library and waits for nothing.
pub fn init() {
    if !in_the_game() || !wanted(&settings::read()) {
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
    fn it_is_on_unless_turned_off() {
        assert!(wanted(""));
        assert!(wanted("ui_language=en\nfaster_loading=1\n"));
        assert!(wanted("faster_loading=what\n"));
        assert!(!wanted("faster_loading=0\n"));
        assert!(!wanted("Faster_Loading = false\n"));
    }

    #[test]
    fn another_program_is_left_alone() {
        init();
        assert_eq!(registry::feature_state(FEATURE), None);
    }
}
