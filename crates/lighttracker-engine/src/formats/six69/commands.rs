use crate::tables::effect_codes::Effect;

pub(super) const COMMAND_NONE: u8 = 0xff;

#[must_use]
pub(super) const fn six69_command_of_byte(byte: u8) -> (Effect, u8) {
    let effect = match byte >> 4 {
        0 => Effect::FrequencySlideUp,
        1 => Effect::FrequencySlideDown,
        2 => Effect::FrequencyPorta,
        3 => Effect::FrequencyAdjust,
        4 => Effect::FrequencyVibrato,
        5 => Effect::SetSpeed,
        6 => Effect::BalanceSlide,
        7 => Effect::SlotRetrig,
        _ => return (Effect::EndsLasting, byte),
    };
    (effect, byte & 0x0f)
}

#[must_use]
pub(crate) const fn six69_byte_of(effect: u8, parameter: u8) -> Option<u8> {
    let mut byte = 0_u8;
    while byte < COMMAND_NONE {
        let (eff, param) = six69_command_of_byte(byte);
        if eff.as_u8() == effect && param == parameter {
            return Some(byte);
        }
        byte += 1;
    }
    None
}

#[must_use]
pub(crate) fn six69_letter_of(byte: u8) -> char {
    char::from(b'A' + (byte >> 4))
}

#[must_use]
pub(crate) fn six69_volume_of(nibble: u8) -> u8 {
    let scaled = (u16::from(nibble & 0x0f) * 64 + 8) / 15;
    u8::try_from(scaled).unwrap_or(64)
}
