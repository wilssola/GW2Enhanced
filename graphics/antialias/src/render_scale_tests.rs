//! Tests of how the size of the scene is chosen and given back, and of where the game keeps it (with `GW2_EXE`).

use super::*;

const NATIVE: f32 = 1.0;
const QUALITY: f32 = 1.0 / 1.5;
const HALF: f32 = 0.5;

fn fields() -> Fields {
    Fields { aspect: 16.0 / 9.0, scale: NATIVE, window: [2560, 1440], limits: [0.0, 4096.0] }
}

#[test]
fn the_scale_is_set_once_changed_with_the_mode_and_given_back() {
    let mut k = Keeper::new();
    assert_eq!(k.step(NATIVE, None), None);
    assert_eq!(k.step(NATIVE, Some(QUALITY)), Some(QUALITY));
    assert_eq!(k.step(QUALITY, Some(QUALITY)), None);
    assert_eq!(k.step(QUALITY, Some(HALF)), Some(HALF), "another mode");
    assert_eq!(k.step(HALF, None), Some(NATIVE), "the player's, not the last mode's");
    assert_eq!(k.step(NATIVE, None), None);
    assert!(k.held.is_none());
}

#[test]
fn going_on_and_off_again_always_ends_at_the_player_s_size() {
    for player in [0.7, NATIVE, 1.5] {
        let (mut k, mut now) = (Keeper::new(), player);
        for i in 0..100 {
            let want = [None, Some(QUALITY), Some(0.58), None, Some(HALF)][i * 7 % 5];
            now = k.step(now, want).unwrap_or(now);
            assert_eq!(now, want.unwrap_or(player), "step {i}");
        }
        assert_eq!(k.step(now, None).unwrap_or(now), player);
    }
}

#[test]
fn a_scale_that_lasts_is_the_player_s_choice() {
    let mut k = Keeper::new();
    k.step(NATIVE, Some(QUALITY));
    // For a moment (the game's own screenshot): ours comes back by itself.
    for _ in 0..SETTLED - 1 {
        assert_eq!(k.step(1.5, Some(QUALITY)), None);
    }
    assert_eq!(k.step(QUALITY, Some(QUALITY)), None);
    // For good: it is what DLSS goes back to later.
    for _ in 0..SETTLED {
        assert_eq!(k.step(1.5, Some(QUALITY)), None);
    }
    assert_eq!(k.step(1.5, Some(QUALITY)), Some(QUALITY));
    assert_eq!(k.step(QUALITY, None), Some(1.5));
}

#[test]
fn going_off_during_a_change_of_the_game_still_gives_the_size_back() {
    let mut k = Keeper::new();
    k.step(NATIVE, Some(QUALITY));
    assert_eq!(k.step(1.5, None), None);
    assert_eq!(k.step(QUALITY, None), Some(NATIVE));
}

#[test]
fn another_structure_is_never_changed() {
    let bad = [
        Fields { scale: 0.0, ..fields() },
        Fields { scale: f32::NAN, ..fields() },
        Fields { aspect: -1.0, ..fields() },
        Fields { window: [70000, 1440], ..fields() },
        Fields { limits: [4096.0, 0.0], ..fields() },
        Fields { limits: [0.0, f32::NAN], ..fields() },
    ];
    for f in bad {
        assert!(Keeper::new().turn(&f, Some(HALF)).is_err(), "{f:?}");
        let mut k = Keeper::new();
        assert_eq!(k.turn(&fields(), Some(HALF)), Ok(Some(HALF)));
        assert_eq!(k.turn(&f, Some(HALF)), Ok(None), "only this frame is left out: {f:?}");
        assert_eq!(k.turn(&Fields { scale: HALF, ..fields() }, None), Ok(Some(NATIVE)));
    }
}

#[test]
fn a_window_without_a_size_waits() {
    let mut k = Keeper::new();
    assert_eq!(k.turn(&Fields { window: [0, 0], ..fields() }, Some(HALF)), Ok(None));
    assert_eq!(k.turn(&fields(), Some(HALF)), Ok(Some(HALF)));
}

#[test]
fn the_option_names_the_structure_and_the_function() {
    // movaps xmm2, xmm1; lea rcx, [rip + 0x100]; movaps xmm1, xmm0; xor r9d, r9d; jmp -0x20
    let code = [0x0F, 0x28, 0xD1, 0x48, 0x8D, 0x0D, 0x00, 0x01, 0, 0, 0x0F, 0x28, 0xC8, 0x45, 0x33, 0xC9, 0xE9, 0xE0, 0xFF, 0xFF, 0xFF];
    assert_eq!(code.len(), OPTION_BYTES);
    assert_eq!(option_points_to(&code, 0x1000), Some((0x1000 + 10 + 0x100, 0x1000 + 21 - 0x20)));
    assert_eq!(option_points_to(&code[..20], 0x1000), None);
}

#[test]
fn the_game_has_the_three_functions() {
    let Some(path) = std::env::var_os("GW2_EXE") else { return eprintln!("skipped: set GW2_EXE") };
    let file = std::fs::read(path).expect("read GW2_EXE");
    let module = Module::from_file_bytes(&file).expect("the game's file");
    let find = |site: &Site| resolve(&module, site).unwrap_or_else(|e| panic!("{}: {e:?}", site.name)).rva;
    let (_, option, set) = (find(&FRAME), find(&OPTION), find(&SET));
    let (targets, goes_on) = option_points_to(module.code_at(option, OPTION_BYTES).unwrap(), option).unwrap();
    assert_eq!(goes_on, set);
    assert!(!module.contains_code(targets) && targets % 8 == 0, "{targets:#x} is data");
}

#[test]
fn the_scene_has_the_size_the_engine_cuts_it_to() {
    // As seen in the game for the three modes.
    let got = [1.0 / 1.5, 0.58, 0.5].map(|s| scaled((2560, 1440), s));
    assert_eq!(got, [(1706, 960), (1484, 835), (1280, 720)]);
    assert_eq!(scaled((1920, 1080), 1.0 / 1.5), (1280, 720));
}
