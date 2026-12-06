use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::PI;

use crate::convert::f64_to_f32;
use crate::math::{cos, log2, sin, sqrt};
use crate::model::{MODULE_FORMATS, ModFilterRule, ModuleFormat};
use crate::playback::mod_filter::{
    A500_CORNER_HZ, A1200_CORNER_HZ, LED_CORNER_HZ, MOD_FILTER_DEFAULT, MOD_FILTERS, ModFilter,
    ModFilterStage, led_damping,
};

const RESPONSE_FRAMES: usize = 4_096;
const FREQUENCIES: [f64; 8] = [
    100.0, 1_000.0, 3_275.0, 4_900.0, 8_000.0, 12_000.0, 16_000.0, 20_000.0,
];
// (sample_rate_hz, LED dB tolerance up to 16 kHz); 32 kHz allows 1 dB near 3/4 Nyquist.
const RATES: [(f64, f64); 4] = [
    (32_000.0, 1.0),
    (44_100.0, 0.5),
    (48_000.0, 0.5),
    (96_000.0, 0.5),
];

fn noise(len: u32) -> Vec<f32> {
    (0..len)
        .map(|n| {
            let hashed = n.wrapping_mul(2_654_435_761) >> 16;
            f32::from(u16::try_from(hashed).unwrap_or(0)) / 32_768.0 - 1.0
        })
        .collect()
}

fn bits(frames: &[f32]) -> Vec<u32> {
    frames.iter().map(|value| value.to_bits()).collect()
}

fn decibels(magnitude: f64) -> f64 {
    20.0 * log2(magnitude) / log2(10.0)
}

fn rc_prototype(corner_hz: f64, frequency: f64) -> f64 {
    let ratio = frequency / corner_hz;
    1.0 / sqrt(1.0 + ratio * ratio)
}

fn led_prototype(frequency: f64) -> f64 {
    let x = frequency / LED_CORNER_HZ;
    let real = 1.0 - x * x;
    let imaginary = led_damping() * x;
    1.0 / sqrt(real * real + imaginary * imaginary)
}

// Leading zero frame settles fresh filter memory before the unit impulse.
fn impulse_response(model: ModFilter, rate: f64, led_on: bool) -> Vec<f32> {
    let mut stage = ModFilterStage::new(model, rate, ModuleFormat::Mod, ModFilterRule::ByFormat);
    let mut left = vec![0.0_f32; RESPONSE_FRAMES + 1];
    let mut right = vec![0.0_f32; RESPONSE_FRAMES + 1];
    if let Some(impulse) = left.get_mut(1) {
        *impulse = 1.0;
    }
    stage.run_stereo(&mut left, &mut right, 0, RESPONSE_FRAMES + 1, led_on);
    left.split_off(1)
}

fn magnitude_at(response: &[f32], frequency: f64, rate: f64) -> f64 {
    let step = 2.0 * PI * frequency / rate;
    let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
    for (frame, &value) in (0_u32..).zip(response) {
        let phase = step * f64::from(frame);
        real += f64::from(value) * cos(phase);
        imaginary -= f64::from(value) * sin(phase);
    }
    sqrt(real * real + imaginary * imaginary)
}

#[test]
fn the_options_are_off_a500_and_a1200_in_code_order_with_off_the_default() {
    assert_eq!(
        MOD_FILTERS,
        [ModFilter::Off, ModFilter::A500, ModFilter::A1200]
    );
    assert_eq!(MOD_FILTER_DEFAULT, ModFilter::Off);
    assert_eq!(ModFilter::default(), ModFilter::Off);
    for (code, model) in (0_u8..).zip(MOD_FILTERS) {
        assert_eq!(model.as_u8(), code);
        assert_eq!(ModFilter::from_u8(code), Some(model));
    }
    assert_eq!(ModFilter::from_u8(3), None);
    assert_eq!(MOD_FILTERS.map(ModFilter::name), ["off", "a500", "a1200"]);
}

#[test]
fn each_model_holds_its_analog_prototypes_magnitude_at_the_chosen_frequencies() {
    for (rate, led_tolerance_to_16k_db) in RATES {
        for (model, corner_hz, tolerance_db) in [
            (ModFilter::A500, A500_CORNER_HZ, 1.0),
            (ModFilter::A1200, A1200_CORNER_HZ, 0.5),
        ] {
            let fixed = impulse_response(model, rate, false);
            let through_led = impulse_response(model, rate, true);
            for frequency in FREQUENCIES.into_iter().filter(|&f| f < 0.95 * rate / 2.0) {
                let fixed_db = decibels(magnitude_at(&fixed, frequency, rate));
                let fixed_error = fixed_db - decibels(rc_prototype(corner_hz, frequency));
                assert!(
                    fixed_error.abs() <= tolerance_db,
                    "{model:?} at {rate} Hz, {frequency} Hz: {fixed_error:+.3} dB off its RC prototype"
                );
                let led_db = decibels(magnitude_at(&through_led, frequency, rate)) - fixed_db;
                let led_error = led_db - decibels(led_prototype(frequency));
                let led_tolerance_db = if frequency <= 16_000.0 {
                    led_tolerance_to_16k_db
                } else {
                    2.0
                };
                assert!(
                    led_error.abs() <= led_tolerance_db,
                    "LED filter after {model:?} at {rate} Hz, {frequency} Hz: {led_error:+.3} dB off its prototype"
                );
            }
        }
    }
}

#[test]
fn the_corners_sit_where_the_models_put_them() {
    let rate = 48_000.0;
    let fixed = impulse_response(ModFilter::A500, rate, false);
    let through_led = impulse_response(ModFilter::A500, rate, true);
    let at_corner = decibels(magnitude_at(&fixed, A500_CORNER_HZ, rate));
    assert!((at_corner + 3.0103).abs() < 0.15, "{at_corner}");
    let led_at_corner = decibels(magnitude_at(&through_led, LED_CORNER_HZ, rate))
        - decibels(magnitude_at(&fixed, LED_CORNER_HZ, rate));
    assert!(
        (led_at_corner - decibels(1.0 / led_damping())).abs() < 0.01,
        "{led_at_corner}"
    );
    assert!((decibels(1.0 / led_damping()) + 3.71).abs() < 0.005);
    let leakage = impulse_response(ModFilter::A1200, rate, false);
    let at_1k = decibels(magnitude_at(&leakage, 1_000.0, rate));
    assert!(at_1k.abs() < 0.01, "{at_1k}");
}

#[test]
fn off_and_every_format_but_mod_leave_the_frames_untouched() {
    let frames = noise(512);
    for format in MODULE_FORMATS {
        for model in MOD_FILTERS {
            let mut stage = ModFilterStage::new(model, 48_000.0, format, ModFilterRule::ByFormat);
            let acts = model != ModFilter::Off && format == ModuleFormat::Mod;
            assert_eq!(stage.acts(), acts, "{model:?} on {format:?}");
            assert_eq!(stage.model(), model);
            let (mut left, mut right, mut mono) = (frames.clone(), frames.clone(), frames.clone());
            stage.run_stereo(&mut left, &mut right, 0, frames.len(), true);
            stage.run_mono(&mut mono, 0, frames.len(), true);
            let same = |a: &[f32]| bits(a) == bits(&frames);
            assert_eq!(
                same(&left) && same(&right) && same(&mono),
                !acts,
                "{model:?} on {format:?}"
            );
        }
    }
    for rate in [0.0, -48_000.0, f64::NAN, f64::INFINITY] {
        assert!(
            !ModFilterStage::new(
                ModFilter::A500,
                rate,
                ModuleFormat::Mod,
                ModFilterRule::ByFormat
            )
            .acts()
        );
    }
    let off_rule = ModFilterStage::new(
        ModFilter::A500,
        48_000.0,
        ModuleFormat::Mod,
        ModFilterRule::Off,
    );
    assert!(!off_rule.acts());
    assert_eq!(off_rule.model(), ModFilter::A500);
}

#[test]
fn both_sides_filter_alike_and_forgetting_the_memory_repeats_a_run() {
    let input = noise(300);
    for model in [ModFilter::A500, ModFilter::A1200] {
        let mut stage =
            ModFilterStage::new(model, 44_100.0, ModuleFormat::Mod, ModFilterRule::ByFormat);
        let (mut left, mut right) = (input.clone(), input.clone());
        stage.run_stereo(&mut left, &mut right, 0, input.len(), true);
        assert_eq!(bits(&left), bits(&right));
        assert_ne!(bits(&left), bits(&input));
        stage.forget();
        let mut mono = input.clone();
        stage.run_mono(&mut mono, 0, input.len(), true);
        assert_eq!(bits(&mono), bits(&left));
        stage.forget();
        let (mut again_left, mut again_right) = (input.clone(), input.clone());
        stage.run_stereo(&mut again_left, &mut again_right, 0, input.len(), true);
        assert_eq!(bits(&again_left), bits(&left));
    }
}

#[test]
fn a_fresh_memory_settles_on_its_first_frame_so_a_change_of_model_makes_no_click() {
    for model in [ModFilter::A500, ModFilter::A1200] {
        for led_on in [false, true] {
            let mut stage =
                ModFilterStage::new(model, 48_000.0, ModuleFormat::Mod, ModFilterRule::ByFormat);
            let (mut left, mut right) = (vec![0.5_f32; 64], vec![-0.25_f32; 64]);
            stage.run_stereo(&mut left, &mut right, 0, 64, led_on);
            assert!(
                left.iter()
                    .all(|&value| (f64::from(value) - 0.5).abs() < 1e-6),
                "{model:?} {led_on}"
            );
            assert!(
                right
                    .iter()
                    .all(|&value| (f64::from(value) + 0.25).abs() < 1e-6),
                "{model:?} {led_on}"
            );
        }
    }
    let tone: Vec<f32> = (0_u16..2_000)
        .map(|frame| {
            let phase = 2.0 * PI * 220.0 * (f64::from(frame) - 1_000.0) / 48_000.0;
            f64_to_f32(0.5 * sin(phase + PI / 2.0))
        })
        .collect();
    let (mut output, mut right) = (tone.clone(), tone);
    let mut before = ModFilterStage::new(
        ModFilter::A500,
        48_000.0,
        ModuleFormat::Mod,
        ModFilterRule::ByFormat,
    );
    before.run_stereo(&mut output, &mut right, 0, 1_000, true);
    let mut after = ModFilterStage::new(
        ModFilter::A1200,
        48_000.0,
        ModuleFormat::Mod,
        ModFilterRule::ByFormat,
    );
    after.run_stereo(&mut output, &mut right, 1_000, 1_000, true);
    let at = |frame: usize| f64::from(output.get(frame).copied().unwrap_or(0.0));
    assert!(
        at(999) > 0.45,
        "premise: the tone's crest reaches the change ({})",
        at(999)
    );
    assert!(
        (at(1_000) - at(999)).abs() < 0.02,
        "the change moved the output by {}",
        at(1_000) - at(999)
    );
}

#[test]
fn the_led_filter_runs_while_it_is_off_so_switching_it_resumes_its_output() {
    let input = noise(2_000);
    let half = input.len() / 2;
    let run = |led_first: bool, led_then: bool| {
        let mut stage = ModFilterStage::new(
            ModFilter::A500,
            48_000.0,
            ModuleFormat::Mod,
            ModFilterRule::ByFormat,
        );
        let (mut left, mut right) = (input.clone(), input.clone());
        stage.run_stereo(&mut left, &mut right, 0, half, led_first);
        stage.run_stereo(&mut left, &mut right, half, input.len() - half, led_then);
        left
    };
    let switched_on = bits(&run(false, true));
    let on = bits(&run(true, true));
    let switched_off = bits(&run(true, false));
    let off = bits(&run(false, false));
    assert_eq!(switched_on.get(half..), on.get(half..));
    assert_eq!(switched_off.get(half..), off.get(half..));
    assert_ne!(on.get(..half), off.get(..half));
}

#[test]
fn low_rates_design_stable_filters_with_unit_gain_at_dc() {
    for rate in [4_000.0, 6_000.0, 8_000.0, 11_025.0, 22_050.0] {
        for model in [ModFilter::A500, ModFilter::A1200] {
            for led_on in [false, true] {
                let response = impulse_response(model, rate, led_on);
                assert!(response.iter().all(|value| value.is_finite()));
                let tail = response.get(RESPONSE_FRAMES - 64..).unwrap_or(&[]);
                assert!(
                    tail.iter().all(|value| value.abs() < 1e-12),
                    "{model:?} {rate} {led_on}"
                );
                let dc: f64 = response.iter().map(|&value| f64::from(value)).sum();
                assert!(
                    (dc - 1.0).abs() < 1e-5,
                    "{model:?} at {rate} Hz, LED {led_on}: DC gain {dc}"
                );
            }
        }
    }
}
