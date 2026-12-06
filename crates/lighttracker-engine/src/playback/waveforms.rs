use crate::math::sin;
use crate::model::{CommandsSet, RandomWaveRule, VibratoType};

// FT2 half-sine table (`floor(255 * sin(step * PI / 32))`).
const SINE_TABLE: [u8; 32] = [
    0, 24, 49, 74, 97, 120, 141, 161, 180, 197, 212, 224, 235, 244, 250, 253, 255, 253, 250, 244,
    235, 224, 212, 197, 180, 161, 141, 120, 97, 74, 49, 24,
];

// Draft rule set rounded half-sine (`round(255 * sin(step * PI / 32))`).
const DRAFT_SINE_TABLE: [u8; 32] = [
    0, 25, 50, 74, 98, 120, 142, 162, 180, 197, 212, 225, 236, 244, 250, 254, 255, 254, 250, 244,
    236, 225, 212, 197, 180, 162, 142, 120, 98, 74, 50, 25,
];

// Full-cycle 64-step rounded sine for Hertz vibrato (`round(127 * sin(step * PI / 32))`).
const TABLE_SINE: [i8; 64] = [
    0, 12, 25, 37, 49, 60, 71, 81, 90, 98, 106, 112, 117, 122, 125, 126, 127, 126, 125, 122, 117,
    112, 106, 98, 90, 81, 71, 60, 49, 37, 25, 12, 0, -12, -25, -37, -49, -60, -71, -81, -90, -98,
    -106, -112, -117, -122, -125, -126, -127, -126, -125, -122, -117, -112, -106, -98, -90, -81,
    -71, -60, -49, -37, -25, -12,
];

// ST3 / OpenMPT 64-step random modulation table (`-127..=125`).
const MOD_RANDOM_TABLE: [i8; 64] = [
    98, -127, -43, 88, 102, 41, -65, -94, 125, 20, -71, -86, -70, -32, -16, -96, 17, 72, 107, -5,
    116, -69, -62, -40, 10, -61, 65, 109, -18, -38, -13, -76, -23, 88, 21, -94, 8, 106, 21, -112,
    6, 109, 20, -88, -30, 9, -127, 118, 42, -34, 89, -4, -51, -72, 21, -29, 112, 123, 84, -101,
    -92, 98, -54, -95,
];

pub(super) const WAVE_KEEPS_PHASE: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
enum WaveShape {
    Sine = 0,
    RampDown = 1,
    Square = 2,
    Random = 3,
}

impl WaveShape {
    #[must_use]
    const fn from_control(control: u8) -> Self {
        match control & 3 {
            0 => Self::Sine,
            1 => Self::RampDown,
            2 => Self::Square,
            _ => Self::Random,
        }
    }
}

fn libopenmpt_ramp(position: u8) -> i32 {
    let step = (position >> 2) & 63;
    let base = if step < 32 { 0 } else { 255 };
    base - 4 * i32::from(step)
}

fn sine_wave(position: u8, table: &[u8; 32]) -> f64 {
    let idx = usize::from((position >> 2) & 31);
    let value = f64::from(table.get(idx).copied().unwrap_or(0));
    if (position & 128) != 0 { -value } else { value }
}

const fn square_wave(position: u8) -> f64 {
    if (position & 128) == 0 { 255.0 } else { -255.0 }
}

fn random_table_wave(position: u8) -> f64 {
    let idx = usize::from((position >> 2) & 63);
    f64::from(MOD_RANDOM_TABLE.get(idx).copied().unwrap_or(0)) * 2.0
}

#[must_use]
pub(super) fn wave_value_ruled(
    control: u8,
    position: u8,
    commands: CommandsSet,
    random_wave: RandomWaveRule,
) -> f64 {
    match WaveShape::from_control(control) {
        WaveShape::RampDown => match commands {
            CommandsSet::Draft => 255.0 - (f64::from(position) * 510.0) / 256.0,
            CommandsSet::FastTracker => 2.0 * (0.0 - f64::from(libopenmpt_ramp(position))),
            CommandsSet::Extended => 2.0 * f64::from(libopenmpt_ramp(position)),
        },
        WaveShape::Square => square_wave(position),
        WaveShape::Sine => sine_wave(
            position,
            if matches!(commands, CommandsSet::Draft) {
                &DRAFT_SINE_TABLE
            } else {
                &SINE_TABLE
            },
        ),
        WaveShape::Random => match (random_wave, commands) {
            (RandomWaveRule::Table, _) | (RandomWaveRule::ByCommands, CommandsSet::Extended) => {
                random_table_wave(position)
            }
            (RandomWaveRule::ByCommands, CommandsSet::Draft) => {
                sine_wave(position, &DRAFT_SINE_TABLE)
            }
            (RandomWaveRule::ByCommands, CommandsSet::FastTracker) => square_wave(position),
        },
    }
}

#[must_use]
pub(super) fn tremolo_value_ruled(
    control: u8,
    position: u8,
    vibrato_position: u8,
    commands: CommandsSet,
    random_wave: RandomWaveRule,
) -> f64 {
    match WaveShape::from_control(control) {
        WaveShape::RampDown => match commands {
            CommandsSet::Draft | CommandsSet::Extended => {
                wave_value_ruled(control, position, commands, random_wave)
            }
            CommandsSet::FastTracker => {
                let climb = (u16::from(position >> 2) * 4) & 127;
                let ramp = if (vibrato_position & 128) == 0 {
                    climb
                } else {
                    climb ^ 127
                };
                let signed = if (position & 128) == 0 {
                    f64::from(ramp)
                } else {
                    0.0 - f64::from(ramp)
                };
                2.0 * signed
            }
        },
        WaveShape::Sine | WaveShape::Square | WaveShape::Random => {
            wave_value_ruled(control, position, commands, random_wave)
        }
    }
}

#[must_use]
pub(super) fn table_wave_value_ruled(
    control: u8,
    position: u8,
    commands: CommandsSet,
    random_wave: RandomWaveRule,
) -> f64 {
    match WaveShape::from_control(control) {
        WaveShape::Sine => {
            let idx = usize::from((position >> 2) & 63);
            f64::from(TABLE_SINE.get(idx).copied().unwrap_or(0))
        }
        WaveShape::Random => {
            let idx = usize::from((position >> 2) & 63);
            let use_table = matches!(random_wave, RandomWaveRule::Table)
                || matches!(commands, CommandsSet::Extended);
            if use_table {
                f64::from(MOD_RANDOM_TABLE.get(idx).copied().unwrap_or(0))
            } else {
                f64::from(TABLE_SINE.get(idx).copied().unwrap_or(0))
            }
        }
        WaveShape::RampDown | WaveShape::Square => {
            wave_value_ruled(control, position, commands, random_wave) / 2.0
        }
    }
}

fn auto_vibrato_non_draft(vibrato_type: VibratoType, position: u8) -> f64 {
    match vibrato_type {
        VibratoType::Sine => {
            -sin((f64::from(position) / 256.0) * core::f64::consts::PI * 2.0) * 64.0
        }
        VibratoType::Square => {
            if position < 128 {
                -64.0
            } else {
                64.0
            }
        }
        VibratoType::RampDown => f64::from(position.wrapping_add(128)) / 2.0 - 64.0,
        VibratoType::RampUp => 64.0 - f64::from(position.wrapping_add(128)) / 2.0,
        VibratoType::Random => f64::from(
            MOD_RANDOM_TABLE
                .get(usize::from(position & 63))
                .copied()
                .unwrap_or(0),
        ),
    }
}

// Output in `-64.0..=64.0`, except `Random` under FT2/Extended uses `MOD_RANDOM_TABLE` (`-127..=125`).
#[must_use]
pub(super) fn auto_vibrato_value(
    vibrato_type: VibratoType,
    position: u8,
    commands: CommandsSet,
) -> f64 {
    match commands {
        CommandsSet::Draft => match vibrato_type {
            VibratoType::Sine | VibratoType::Random => {
                sin((f64::from(position) / 256.0) * core::f64::consts::PI * 2.0) * 64.0
            }
            VibratoType::Square => {
                if position < 128 {
                    64.0
                } else {
                    -64.0
                }
            }
            VibratoType::RampDown => 64.0 - (f64::from(position) / 256.0) * 128.0,
            VibratoType::RampUp => (f64::from(position) / 256.0) * 128.0 - 64.0,
        },
        CommandsSet::FastTracker | CommandsSet::Extended => {
            auto_vibrato_non_draft(vibrato_type, position)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DRAFT_SINE_TABLE, MOD_RANDOM_TABLE, SINE_TABLE, TABLE_SINE, auto_vibrato_value,
        tremolo_value_ruled, wave_value_ruled,
    };
    use crate::math::{floor, round_half_up, sin};
    use crate::model::{CommandsSet, RandomWaveRule, VibratoType};

    fn wave_value(control: u8, position: u8, commands: CommandsSet) -> f64 {
        wave_value_ruled(control, position, commands, RandomWaveRule::ByCommands)
    }

    #[test]
    fn const_waveform_tables_quarter_points_and_signed_zeros_match_laws() {
        assert_eq!(SINE_TABLE.len(), 32);
        assert_eq!(SINE_TABLE.first().copied(), Some(0));
        assert_eq!(SINE_TABLE.get(1).copied(), Some(24));
        assert_eq!(SINE_TABLE.get(8).copied(), Some(180));
        assert_eq!(SINE_TABLE.get(16).copied(), Some(255));

        assert_eq!(DRAFT_SINE_TABLE.len(), 32);
        assert_eq!(DRAFT_SINE_TABLE.first().copied(), Some(0));
        assert_eq!(DRAFT_SINE_TABLE.get(1).copied(), Some(25));
        assert_eq!(DRAFT_SINE_TABLE.get(8).copied(), Some(180));
        assert_eq!(DRAFT_SINE_TABLE.get(16).copied(), Some(255));

        for (step, (&sine_val, &draft_val)) in
            SINE_TABLE.iter().zip(DRAFT_SINE_TABLE.iter()).enumerate()
        {
            let step_u8 = u8::try_from(step).unwrap_or(0);
            let radians = (f64::from(step_u8) * core::f64::consts::PI) / 32.0;
            assert_eq!(
                f64::from(sine_val).to_bits(),
                floor(255.0 * sin(radians)).to_bits()
            );
            assert_eq!(
                f64::from(draft_val).to_bits(),
                round_half_up(255.0 * sin(radians)).to_bits()
            );
        }
        for (step, &table_val) in TABLE_SINE.iter().enumerate() {
            let step_u8 = u8::try_from(step).unwrap_or(0);
            let radians = (f64::from(step_u8) * core::f64::consts::PI) / 32.0;
            assert_eq!(
                f64::from(table_val).to_bits(),
                round_half_up(127.0 * sin(radians)).to_bits()
            );
        }

        let quarters: [u8; 4] = [0, 64, 128, 192];
        for commands in [
            CommandsSet::Draft,
            CommandsSet::FastTracker,
            CommandsSet::Extended,
        ] {
            assert_eq!(
                quarters.map(|at| wave_value(0, at, commands).to_bits()),
                [0.0_f64, 255.0, -0.0, -255.0].map(f64::to_bits)
            );
            let exp_ramp = match commands {
                CommandsSet::Draft => [255.0, 127.5, 0.0, -127.5],
                CommandsSet::FastTracker => [0.0, 128.0, -254.0, -126.0],
                CommandsSet::Extended => [0.0, -128.0, 254.0, 126.0],
            };
            assert_eq!(
                quarters.map(|at| wave_value(1, at, commands).to_bits()),
                exp_ramp.map(f64::to_bits)
            );
            assert_eq!(
                quarters.map(|at| wave_value(2, at, commands).to_bits()),
                [255.0_f64, 255.0, -255.0, -255.0].map(f64::to_bits)
            );
            for at in quarters {
                assert_eq!(
                    wave_value(6, at, commands).to_bits(),
                    wave_value(2, at, commands).to_bits()
                );
            }
        }
        assert_eq!(
            wave_value(0, 4, CommandsSet::Draft).to_bits(),
            25.0_f64.to_bits()
        );
        assert_eq!(
            wave_value(0, 4, CommandsSet::FastTracker).to_bits(),
            24.0_f64.to_bits()
        );
        assert_eq!(
            wave_value(0, 4, CommandsSet::Extended).to_bits(),
            24.0_f64.to_bits()
        );

        assert_eq!(
            quarters.map(|at| wave_value(3, at, CommandsSet::Draft).to_bits()),
            [0.0_f64, 255.0, -0.0, -255.0].map(f64::to_bits)
        );
        assert_eq!(
            quarters.map(|at| wave_value(3, at, CommandsSet::FastTracker).to_bits()),
            [255.0_f64, 255.0, -255.0, -255.0].map(f64::to_bits)
        );
        assert_eq!(MOD_RANDOM_TABLE.len(), 64);
        assert_eq!(
            [0_u8, 4, 8, 12].map(|at| wave_value(3, at, CommandsSet::Extended).to_bits()),
            [196.0_f64, -254.0, -86.0, 176.0].map(f64::to_bits)
        );

        assert_eq!(
            quarters.map(
                |at| auto_vibrato_value(VibratoType::Square, at, CommandsSet::Draft).to_bits()
            ),
            [64.0_f64, 64.0, -64.0, -64.0].map(f64::to_bits)
        );
        assert_eq!(
            quarters.map(|at| {
                auto_vibrato_value(VibratoType::RampDown, at, CommandsSet::Draft).to_bits()
            }),
            [64.0_f64, 32.0, 0.0, -32.0].map(f64::to_bits)
        );
        assert_eq!(
            quarters.map(|at| {
                auto_vibrato_value(VibratoType::RampUp, at, CommandsSet::Draft).to_bits()
            }),
            [-64.0_f64, -32.0, 0.0, 32.0].map(f64::to_bits)
        );
        assert_eq!(
            auto_vibrato_value(VibratoType::Sine, 0, CommandsSet::Draft).to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(
            auto_vibrato_value(VibratoType::Sine, 64, CommandsSet::Draft).to_bits(),
            64.0_f64.to_bits()
        );

        for commands in [CommandsSet::FastTracker, CommandsSet::Extended] {
            assert_eq!(
                quarters.map(|at| auto_vibrato_value(VibratoType::Square, at, commands).to_bits()),
                [-64.0_f64, -64.0, 64.0, 64.0].map(f64::to_bits)
            );
            assert_eq!(
                quarters
                    .map(|at| auto_vibrato_value(VibratoType::RampDown, at, commands).to_bits()),
                [0.0_f64, 32.0, -64.0, -32.0].map(f64::to_bits)
            );
            assert_eq!(
                quarters.map(|at| auto_vibrato_value(VibratoType::RampUp, at, commands).to_bits()),
                [0.0_f64, -32.0, 64.0, 32.0].map(f64::to_bits)
            );
            assert_eq!(
                auto_vibrato_value(VibratoType::Sine, 0, commands).to_bits(),
                (-0.0_f64).to_bits()
            );
            assert_eq!(
                auto_vibrato_value(VibratoType::Sine, 64, commands).to_bits(),
                (-64.0_f64).to_bits()
            );
        }

        assert_eq!(
            tremolo_value_ruled(
                1,
                128,
                0,
                CommandsSet::FastTracker,
                RandomWaveRule::ByCommands
            )
            .to_bits(),
            0.0_f64.to_bits()
        );
    }
}
