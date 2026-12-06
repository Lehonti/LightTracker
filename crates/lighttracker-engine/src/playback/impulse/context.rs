use crate::playback::impulse::nna::Pool;
use crate::playback::impulse::state::Navigation;

pub(super) const fn letter(command: u8) -> u8 {
    command.wrapping_add(b'A' - 1)
}

pub(super) const fn volume_byte(word: u8) -> Option<u8> {
    word.checked_sub(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Tick {
    // Tick within row across pattern-delay repetitions.
    pub(super) absolute: u32,
    // Tick within current repetition.
    pub(super) within: u32,
    // Repetition length (`speed + fine_delay`).
    pub(super) span: u32,
}

impl Tick {
    pub(super) const fn row_first(self) -> bool {
        self.within == 0
    }
}

pub(super) struct Song<'a> {
    pub(super) speed: &'a mut u32,
    pub(super) tempo: &'a mut f64,
    // Sum of the row's `S6x`.
    pub(super) fine_delay: &'a mut u16,
    pub(super) pattern_delay: &'a mut u8,
    // Only the first `SEx` on a row counts.
    pub(super) pattern_delay_set: &'a mut bool,
    // 0..=256.
    pub(super) global_volume: &'a mut u16,
    pub(super) navigation: &'a mut Navigation,
    pub(super) row: usize,
    pub(super) pool: Pool<'a>,
}
