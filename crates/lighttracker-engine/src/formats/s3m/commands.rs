use crate::tables::effect_codes::Effect;

// M, N, P, Y, Z play nothing in ST3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum S3mLetter {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    O,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
}

impl S3mLetter {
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
            Self::K => 'K',
            Self::L => 'L',
            Self::O => 'O',
            Self::Q => 'Q',
            Self::R => 'R',
            Self::S => 'S',
            Self::T => 'T',
            Self::U => 'U',
            Self::V => 'V',
            Self::W => 'W',
            Self::X => 'X',
        }
    }

    #[must_use]
    const fn effect(self) -> Effect {
        match self {
            Self::A => Effect::SetSpeed,
            Self::B => Effect::Jump,
            Self::C => Effect::PatternBreak,
            Self::D => Effect::VolumeSlideWithFine,
            Self::E => Effect::PortaDownWithFine,
            Self::F => Effect::PortaUpWithFine,
            Self::G => Effect::TonePorta,
            Self::H => Effect::Vibrato,
            Self::I => Effect::Tremor,
            Self::J => Effect::ArpeggioWithMemory,
            Self::K => Effect::VibratoVolumeSlideWithFine,
            Self::L => Effect::TonePortaVolumeSlideWithFine,
            Self::O => Effect::SampleOffset,
            Self::Q => Effect::RetrigFromNote,
            Self::R => Effect::Tremolo,
            Self::S => Effect::ExtendedSt3,
            Self::T => Effect::SetTempo,
            Self::U => Effect::FineVibrato,
            Self::V => Effect::GlobalVolume,
            Self::W => Effect::GlobalVolumeSlideWithFine,
            Self::X => Effect::SetPanTo80,
        }
    }
}

const S3M_COMMANDS: [(S3mLetter, Effect); 21] = [
    (S3mLetter::A, S3mLetter::A.effect()),
    (S3mLetter::B, S3mLetter::B.effect()),
    (S3mLetter::C, S3mLetter::C.effect()),
    (S3mLetter::D, S3mLetter::D.effect()),
    (S3mLetter::E, S3mLetter::E.effect()),
    (S3mLetter::F, S3mLetter::F.effect()),
    (S3mLetter::G, S3mLetter::G.effect()),
    (S3mLetter::H, S3mLetter::H.effect()),
    (S3mLetter::I, S3mLetter::I.effect()),
    (S3mLetter::J, S3mLetter::J.effect()),
    (S3mLetter::K, S3mLetter::K.effect()),
    (S3mLetter::L, S3mLetter::L.effect()),
    (S3mLetter::O, S3mLetter::O.effect()),
    (S3mLetter::Q, S3mLetter::Q.effect()),
    (S3mLetter::R, S3mLetter::R.effect()),
    (S3mLetter::S, S3mLetter::S.effect()),
    (S3mLetter::T, S3mLetter::T.effect()),
    (S3mLetter::U, S3mLetter::U.effect()),
    (S3mLetter::V, S3mLetter::V.effect()),
    (S3mLetter::W, S3mLetter::W.effect()),
    (S3mLetter::X, S3mLetter::X.effect()),
];

#[must_use]
const fn letter_code(letter: S3mLetter) -> u8 {
    match letter {
        S3mLetter::A => 1,
        S3mLetter::B => 2,
        S3mLetter::C => 3,
        S3mLetter::D => 4,
        S3mLetter::E => 5,
        S3mLetter::F => 6,
        S3mLetter::G => 7,
        S3mLetter::H => 8,
        S3mLetter::I => 9,
        S3mLetter::J => 10,
        S3mLetter::K => 11,
        S3mLetter::L => 12,
        S3mLetter::O => 15,
        S3mLetter::Q => 17,
        S3mLetter::R => 18,
        S3mLetter::S => 19,
        S3mLetter::T => 20,
        S3mLetter::U => 21,
        S3mLetter::V => 22,
        S3mLetter::W => 23,
        S3mLetter::X => 24,
    }
}

#[must_use]
pub(super) const fn command_of_code(code: u8) -> Option<Effect> {
    let mut rest: &[(S3mLetter, Effect)] = &S3M_COMMANDS;
    while let Some((&(letter, effect), tail)) = rest.split_first() {
        if letter_code(letter) == code {
            return Some(effect);
        }
        rest = tail;
    }
    None
}

#[must_use]
pub(crate) const fn letter_of(command: u8) -> Option<S3mLetter> {
    let mut rest: &[(S3mLetter, Effect)] = &S3M_COMMANDS;
    while let Some((&(letter, effect), tail)) = rest.split_first() {
        if effect.as_u8() == command {
            return Some(letter);
        }
        rest = tail;
    }
    None
}
