#![cfg(feature = "test-api")]

use lighttracker_engine::{
    OPL_MIDDLE_C_HZ, OplTables, create_opl_voice, release_opl_voice, restore_opl_into,
    snapshot_opl, step_opl_frame, trigger_opl_patch,
};

fn rms_slice(samples: &[f64], start: usize, end: usize) -> f64 {
    let slice = samples.get(start..end).unwrap_or(&[]);
    let mut sum = 0.0;
    for &v in slice {
        sum += v * v;
    }
    let len = u32::try_from(slice.len().max(1)).unwrap_or(1);
    lighttracker_engine::sqrt(sum / f64::from(len))
}

#[test]
fn egt_one_sustains_at_sl_until_release_whereas_egt_zero_decays_into_rr_while_key_on() {
    let tables = OplTables::new();
    let sustained_patch: [u8; 11] = [
        0x21, 0x21, 0x18, 0x00, 0xf4, 0xf4, 0x26, 0x26, 0x00, 0x00, 0x00,
    ];
    let percussive_patch: [u8; 11] = [
        0x01, 0x01, 0x18, 0x00, 0xf4, 0xf4, 0x26, 0x26, 0x00, 0x00, 0x00,
    ];
    let frames = 24_000_usize;
    let mut sustained = vec![0.0_f64; frames];
    let mut percussive = vec![0.0_f64; frames];
    let mut v_sustained = create_opl_voice();
    let mut v_percussive = create_opl_voice();
    trigger_opl_patch(&mut v_sustained, &sustained_patch);
    trigger_opl_patch(&mut v_percussive, &percussive_patch);
    for (s_slot, p_slot) in sustained.iter_mut().zip(percussive.iter_mut()) {
        *s_slot = step_opl_frame(&mut v_sustained, &tables, 440.0, 64.0, 48_000.0);
        *p_slot = step_opl_frame(&mut v_percussive, &tables, 440.0, 64.0, 48_000.0);
    }
    assert!(rms_slice(&sustained, 0, 4_000) > 0.02);
    assert!(rms_slice(&sustained, 18_000, 24_000) > 0.02);
    assert!(rms_slice(&percussive, 18_000, 24_000) < rms_slice(&sustained, 18_000, 24_000) * 0.12);

    release_opl_voice(&mut v_sustained);
    let mut after_release = vec![0.0_f64; frames];
    for slot in &mut after_release {
        *slot = step_opl_frame(&mut v_sustained, &tables, 440.0, 64.0, 48_000.0);
    }
    assert!(
        rms_slice(&after_release, 18_000, 24_000) < rms_slice(&sustained, 18_000, 24_000) * 0.05
    );
}

#[test]
fn carrier_tl_scales_logarithmically_with_volume_and_snapshot_round_trip_is_bit_identical() {
    let tables = OplTables::new();
    let patch: [u8; 11] = [
        0x21, 0x21, 0x10, 0x00, 0xff, 0xff, 0x07, 0x07, 0x00, 0x00, 0x00,
    ];
    let mut full = create_opl_voice();
    let mut half = create_opl_voice();
    trigger_opl_patch(&mut full, &patch);
    trigger_opl_patch(&mut half, &patch);
    let mut out_full = vec![0.0_f64; 4_800];
    let mut out_half = vec![0.0_f64; 4_800];
    for i in 0..2_400_usize {
        if let Some(slot) = out_full.get_mut(i) {
            *slot = step_opl_frame(&mut full, &tables, OPL_MIDDLE_C_HZ, 64.0, 48_000.0);
        }
        if let Some(slot) = out_half.get_mut(i) {
            *slot = step_opl_frame(&mut half, &tables, OPL_MIDDLE_C_HZ, 32.0, 48_000.0);
        }
    }
    let snap = snapshot_opl(&full);
    let mut restored = create_opl_voice();
    restore_opl_into(&mut restored, &snap);
    for i in 2_400..4_800_usize {
        let a = step_opl_frame(&mut full, &tables, 330.0, 48.0, 48_000.0);
        let b = step_opl_frame(&mut restored, &tables, 330.0, 48.0, 48_000.0);
        assert_eq!(b.to_bits(), a.to_bits());
        if let Some(slot) = out_full.get_mut(i) {
            *slot = a;
        }
        if let Some(slot) = out_half.get_mut(i) {
            *slot = step_opl_frame(&mut half, &tables, 330.0, 32.0, 48_000.0);
        }
    }
    let ratio = rms_slice(&out_half, 400, 2_400) / rms_slice(&out_full, 400, 2_400);
    assert!(ratio > 0.01 && ratio < 0.25);
}
