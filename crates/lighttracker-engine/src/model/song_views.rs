use alloc::boxed::Box;

use crate::model::song::SongModelError;

pub const BYTE_WORD_TABLE_LEN: usize = 256;
pub const EFFECT_WORD_TABLE_LEN: usize = 65_536;

const fn is_title_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}' | '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// Trims Unicode whitespace (including `U+FEFF`), returning `fallback` if empty.
#[must_use]
pub fn song_title<'a>(title: &'a str, fallback: &'a str) -> &'a str {
    let trimmed = title.trim_matches(is_title_whitespace);
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
}

#[derive(Debug, Clone)]
pub struct SongTimeline {
    seconds: f64,
    order_starts: Box<[Option<f64>]>,
}

impl SongTimeline {
    /// # Errors
    /// Returns [`SongModelError::NonFiniteOrNegativeTimelineSeconds`] if any timestamp is non-finite or `< 0.0`.
    pub fn new(seconds: f64, order_starts: Box<[Option<f64>]>) -> Result<Self, SongModelError> {
        for value in core::iter::once(seconds).chain(order_starts.iter().flatten().copied()) {
            if !value.is_finite() || value < 0.0 {
                return Err(SongModelError::NonFiniteOrNegativeTimelineSeconds(
                    value.to_bits(),
                ));
            }
        }
        Ok(Self {
            seconds,
            order_starts,
        })
    }
    pub const fn seconds(&self) -> f64 {
        self.seconds
    }
    pub fn order_starts(&self) -> &[Option<f64>] {
        &self.order_starts
    }
    pub fn bit_eq(&self, other: &Self) -> bool {
        self.seconds.to_bits() == other.seconds.to_bits()
            && self.order_starts.len() == other.order_starts.len()
            && self
                .order_starts
                .iter()
                .zip(other.order_starts.iter())
                .all(|(a, b)| match (a, b) {
                    (None, None) => true,
                    (Some(x), Some(y)) => x.to_bits() == y.to_bits(),
                    (None, Some(_)) | (Some(_), None) => false,
                })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellWords {
    notes: Box<[Box<str>]>,
    instruments: Box<[Box<str>]>,
    volumes: Box<[Box<str>]>,
    effect_keys: Box<[u16]>,
    effect_words: Box<[Box<str>]>,
}

impl CellWords {
    /// # Errors
    /// Returns [`SongModelError::InvalidEffectWordTable`] if byte tables != 256, `effect_keys` does not start at `0` / ascend strictly, or lengths differ.
    pub fn new(
        notes: Box<[Box<str>]>,
        instruments: Box<[Box<str>]>,
        volumes: Box<[Box<str>]>,
        effect_keys: Box<[u16]>,
        effect_words: Box<[Box<str>]>,
    ) -> Result<Self, SongModelError> {
        let asc = effect_keys.iter().enumerate().all(|(i, &k)| {
            i.checked_sub(1)
                .and_then(|p| effect_keys.get(p))
                .is_none_or(|&prev| k > prev)
        });
        (notes.len() == BYTE_WORD_TABLE_LEN
            && instruments.len() == BYTE_WORD_TABLE_LEN
            && volumes.len() == BYTE_WORD_TABLE_LEN
            && effect_keys.first().copied() == Some(0)
            && effect_keys.len() == effect_words.len()
            && asc)
            .then_some(Self {
                notes,
                instruments,
                volumes,
                effect_keys,
                effect_words,
            })
            .ok_or(SongModelError::InvalidEffectWordTable)
    }
    pub fn notes(&self) -> &[Box<str>] {
        &self.notes
    }
    pub fn instruments(&self) -> &[Box<str>] {
        &self.instruments
    }
    pub fn volumes(&self) -> &[Box<str>] {
        &self.volumes
    }
    pub fn effect_keys(&self) -> &[u16] {
        &self.effect_keys
    }
    pub fn effect_words(&self) -> &[Box<str>] {
        &self.effect_words
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatCellWords {
    notes: Box<[Box<str>]>,
    instruments: Box<[Box<str>]>,
    volumes: Box<[Box<str>]>,
    effects: Box<[Box<str>]>,
}

impl FormatCellWords {
    /// # Errors
    /// Returns [`SongModelError::InvalidFormatCellWordsLength`] if any slice has the wrong length.
    pub fn new(
        notes: Box<[Box<str>]>,
        instruments: Box<[Box<str>]>,
        volumes: Box<[Box<str>]>,
        effects: Box<[Box<str>]>,
    ) -> Result<Self, SongModelError> {
        (notes.len() == BYTE_WORD_TABLE_LEN
            && instruments.len() == BYTE_WORD_TABLE_LEN
            && volumes.len() == BYTE_WORD_TABLE_LEN
            && effects.len() == EFFECT_WORD_TABLE_LEN)
            .then_some(Self {
                notes,
                instruments,
                volumes,
                effects,
            })
            .ok_or(SongModelError::InvalidFormatCellWordsLength)
    }
    pub fn notes(&self) -> &[Box<str>] {
        &self.notes
    }
    pub fn instruments(&self) -> &[Box<str>] {
        &self.instruments
    }
    pub fn volumes(&self) -> &[Box<str>] {
        &self.volumes
    }
    pub fn effects(&self) -> &[Box<str>] {
        &self.effects
    }
}
