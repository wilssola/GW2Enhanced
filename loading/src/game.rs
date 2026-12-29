//! The game's program as `core` sees it, with every place counted from its base address.

use gw2enhanced_core::{Module, Pattern};

pub struct Game<'a> {
    pub base: usize,
    module: Module<'a>,
}

impl Game<'static> {
    /// The program of this process.
    pub fn current() -> Option<Self> {
        Module::current().map(|(base, module)| Game { base, module })
    }
}

impl<'a> Game<'a> {
    #[cfg(test)]
    pub fn new(base: usize, module: Module<'a>) -> Self {
        Game { base, module }
    }

    /// Every place in the code that looks like `signature`.
    pub fn find_all(&self, signature: &str) -> Vec<usize> {
        let Some(pattern) = Pattern::parse(signature) else {
            return Vec::new();
        };
        pattern
            .find_all(self.module.text)
            .into_iter()
            .map(|at| self.module.text_rva as usize + at)
            .collect()
    }

    /// The one place that looks like `signature`: two are as bad as none.
    pub fn find(&self, signature: &str) -> Option<usize> {
        match self.find_all(signature)[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    /// `N` bytes of the code.
    fn code<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.module.code_at(at.try_into().ok()?, N)?.try_into().ok()
    }

    /// Where the relative operand of the instruction that ends at `end` points to (its last four bytes).
    pub fn target(&self, end: usize) -> Option<usize> {
        end.checked_add_signed(i32::from_le_bytes(self.code(end.checked_sub(4)?)?) as isize)
    }

    /// Where the `call rel32` at `at` goes, if there is one.
    pub fn call(&self, at: usize) -> Option<usize> {
        if self.code(at)? != [0xE8] {
            return None;
        }
        self.target(at + 5)
    }

    /// Whether the data of the program has `bytes` at `at`.
    pub fn has_data(&self, at: usize, bytes: &[u8]) -> bool {
        self.module.data.iter().any(|(start, section)| {
            at.checked_sub(*start as usize)
                .and_then(|from| section.get(from..from + bytes.len()))
                == Some(bytes)
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Where the program is linked for.
    pub const LINKED_FOR: usize = 0x1_4000_0000;
    /// The build the addresses in the tests are of: 211934.
    pub const KNOWN_BUILD: u64 = 0x36be_7260_fb63_147d;

    /// `Gw2-64.exe`: `GW2_EXE`, or `re/Gw2-64.exe` at the root of the repository. None when it is not there.
    pub fn exe() -> Option<std::path::PathBuf> {
        let path = std::env::var_os("GW2_EXE").map_or_else(
            || concat!(env!("CARGO_MANIFEST_DIR"), "/../re/Gw2-64.exe").into(),
            std::path::PathBuf::from,
        );
        path.is_file().then_some(path)
    }

    /// Does `test` with the game's file, and whether it is of the build the addresses in the tests are of.
    pub fn with_the_file(test: impl FnOnce(&Game, bool)) {
        let Some(path) = exe() else {
            return eprintln!("skipped: no Gw2-64.exe (set GW2_EXE)");
        };
        let bytes = std::fs::read(path).unwrap();
        let module = Module::from_file_bytes(&bytes).expect("a program");
        let build = module.fingerprint();
        eprintln!("fingerprint {build:#018x}");
        test(&Game::new(LINKED_FOR, module), build == KNOWN_BUILD);
    }

    /// A program with `code` at 0x1000 and `data` at 0x3000.
    pub fn made_of<'a>(code: &'a [u8], data: &'a [u8]) -> Game<'a> {
        let module = Module {
            text: code,
            text_rva: 0x1000,
            data: vec![(0x3000, data)],
            timestamp: 0,
            size_of_image: 0x5000,
        };
        Game::new(0, module)
    }

    #[test]
    fn places_are_counted_from_the_base() {
        let game = made_of(&[0x90, 1, 2, 0xE8, 0xFB, 0x1F, 0, 0, 1, 9], b"--name");
        assert_eq!(game.find("01 02"), Some(0x1001));
        assert_eq!(game.find("01"), None, "two places");
        assert_eq!(game.find_all("01"), [0x1001, 0x1008]);
        assert_eq!(game.call(0x1003), Some(0x3003));
        assert_eq!(game.call(0x1002), None);
        assert_eq!(game.target(0x100b), None, "past the end");
        assert!(game.has_data(0x3002, b"name") && !game.has_data(0x3003, b"name") && !game.has_data(0x100, b"name"));
    }
}
