use crate::tables::effect_codes::Effect;

// STM K..=O play nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum StmLetter {
    A = 1,
    B = 2,
    C = 3,
    D = 4,
    E = 5,
    F = 6,
    G = 7,
    H = 8,
    I = 9,
    J = 10,
}

impl StmLetter {
    #[must_use]
    pub(crate) const fn as_char(self) -> char {
        match self {
            Self::A => 'A',
            Self::B => 'B',
            Self::C => 'C',
            Self::D => 'D',
            Self::E => 'E',
            Self::F => 'F',
            Self::G => 'G',
            Self::H => 'H',
            Self::I => 'I',
            Self::J => 'J',
        }
    }
}

#[must_use]
pub(super) const fn stm_command_of_letter(letter: StmLetter) -> Effect {
    match letter {
        StmLetter::A => Effect::TempoByte,
        StmLetter::B => Effect::JumpAtPatternEnd,
        StmLetter::C => Effect::PatternBreak,
        StmLetter::D => Effect::VolumeSlideWithFine,
        StmLetter::E => Effect::PortaDownWithFine,
        StmLetter::F => Effect::PortaUpWithFine,
        StmLetter::G => Effect::TonePorta,
        StmLetter::H => Effect::Vibrato,
        StmLetter::I => Effect::Tremor,
        StmLetter::J => Effect::ArpeggioByNote,
    }
}

// ST2 has no parameter memory; only B, C, I act with parameter 0x00.
#[must_use]
pub(super) const fn stm_plays_without_parameter(letter: StmLetter) -> bool {
    matches!(letter, StmLetter::B | StmLetter::C | StmLetter::I)
}

#[must_use]
pub(super) const fn stm_letter_of_code(code: u8) -> Option<StmLetter> {
    match code {
        1 => Some(StmLetter::A),
        2 => Some(StmLetter::B),
        3 => Some(StmLetter::C),
        4 => Some(StmLetter::D),
        5 => Some(StmLetter::E),
        6 => Some(StmLetter::F),
        7 => Some(StmLetter::G),
        8 => Some(StmLetter::H),
        9 => Some(StmLetter::I),
        10 => Some(StmLetter::J),
        _ => None,
    }
}

#[must_use]
pub(crate) const fn stm_letter_of(command: u8) -> Option<StmLetter> {
    match Effect::from_byte(command) {
        Some(Effect::TempoByte) => Some(StmLetter::A),
        Some(Effect::JumpAtPatternEnd) => Some(StmLetter::B),
        Some(Effect::PatternBreak) => Some(StmLetter::C),
        Some(Effect::VolumeSlideWithFine) => Some(StmLetter::D),
        Some(Effect::PortaDownWithFine) => Some(StmLetter::E),
        Some(Effect::PortaUpWithFine) => Some(StmLetter::F),
        Some(Effect::TonePorta) => Some(StmLetter::G),
        Some(Effect::Vibrato) => Some(StmLetter::H),
        Some(Effect::Tremor) => Some(StmLetter::I),
        Some(Effect::ArpeggioByNote) => Some(StmLetter::J),
        Some(_) | None => None,
    }
}
