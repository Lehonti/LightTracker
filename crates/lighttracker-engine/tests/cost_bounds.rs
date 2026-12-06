use lighttracker_engine::{ParseWarning, Song};

fn put(buf: &mut [u8], at: usize, src: &[u8]) {
    if let Some(dst) = buf.get_mut(at..at + src.len()) {
        dst.copy_from_slice(src);
    }
}

fn aliased_s3m(instruments: usize, sample_bytes: usize) -> Vec<u8> {
    let mut bytes = vec![0_u8; 96 + 2 + instruments * 2 + 2];
    put(&mut bytes, 28, &[0x1a, 16, 0, 0]);
    let inst_u16 = u16::try_from(instruments).unwrap_or(0);
    put(&mut bytes, 32, &2_u16.to_le_bytes());
    put(&mut bytes, 34, &inst_u16.to_le_bytes());
    put(&mut bytes, 36, &1_u16.to_le_bytes());
    put(&mut bytes, 40, &0x1320_u16.to_le_bytes());
    put(&mut bytes, 42, &2_u16.to_le_bytes());
    put(&mut bytes, 44, b"SCRM");
    put(&mut bytes, 48, &[64, 6, 125, 0xb0]);
    put(&mut bytes, 64, &[0]);
    for ch in bytes.get_mut(65..96).into_iter().flatten() {
        *ch = 255;
    }
    put(&mut bytes, 96, &[0, 255]);
    while !bytes.len().is_multiple_of(16) {
        bytes.push(0);
    }
    let header_para = u16::try_from(bytes.len() / 16).unwrap_or(0);
    for i in 0..instruments {
        put(&mut bytes, 98 + i * 2, &header_para.to_le_bytes());
    }
    let mut inst = [0_u8; 80];
    put(&mut inst, 0, &[1]); // sample
    let len_u32 = u32::try_from(sample_bytes).unwrap_or(0);
    put(&mut inst, 16, &len_u32.to_le_bytes());
    put(&mut inst, 28, &[64]);
    put(&mut inst, 31, &[2]); // stereo 8-bit
    put(&mut inst, 32, &8363_u32.to_le_bytes());
    put(&mut inst, 76, b"SCRS");
    bytes.extend_from_slice(&inst);

    let pat_para = u16::try_from(bytes.len() / 16).unwrap_or(0);
    put(&mut bytes, 98 + instruments * 2, &pat_para.to_le_bytes());
    bytes.extend_from_slice(&66_u16.to_le_bytes());
    bytes.extend(core::iter::repeat_n(0_u8, 64));
    while !bytes.len().is_multiple_of(16) {
        bytes.push(0);
    }
    let data_para = u32::try_from(bytes.len() / 16).unwrap_or(0);
    let hdr_off = usize::from(header_para) * 16;
    put(
        &mut bytes,
        hdr_off + 13,
        &[u8::try_from((data_para >> 16) & 0xff).unwrap_or(0)],
    );
    put(
        &mut bytes,
        hdr_off + 14,
        &u16::try_from(data_para & 0xffff).unwrap_or(0).to_le_bytes(),
    );
    bytes.extend(core::iter::repeat_n(0x40_u8, sample_bytes));
    bytes
}

fn s3m_with_orders(entries: &[u8]) -> Vec<u8> {
    let ord_len = if entries.len().is_multiple_of(2) {
        entries.len()
    } else {
        entries.len() + 1
    };
    let mut bytes = vec![0_u8; 96 + ord_len + 2];
    put(&mut bytes, 28, &[0x1a, 16, 0, 0]);
    put(
        &mut bytes,
        32,
        &u16::try_from(ord_len).unwrap_or(0).to_le_bytes(),
    );
    put(&mut bytes, 34, &0_u16.to_le_bytes());
    put(&mut bytes, 36, &1_u16.to_le_bytes());
    put(&mut bytes, 40, &0x1320_u16.to_le_bytes());
    put(&mut bytes, 42, &2_u16.to_le_bytes());
    put(&mut bytes, 44, b"SCRM");
    put(&mut bytes, 48, &[64, 6, 125, 0xb0]);
    put(&mut bytes, 64, &[0]);
    for ch in bytes.get_mut(65..96).into_iter().flatten() {
        *ch = 255;
    }
    put(&mut bytes, 96, entries);
    while !bytes.len().is_multiple_of(16) {
        bytes.push(0);
    }
    let pat_para = u16::try_from(bytes.len() / 16).unwrap_or(0);
    put(&mut bytes, 96 + ord_len, &pat_para.to_le_bytes());
    bytes.extend_from_slice(&66_u16.to_le_bytes());
    bytes.extend(core::iter::repeat_n(0_u8, 64));
    bytes
}

#[test]
fn overlapping_s3m_sample_pointers_stay_within_decoded_frame_budget() {
    let bytes = aliased_s3m(255, 4096);
    let opened = Song::open(&bytes);
    assert!(opened.is_ok());
    if let Ok(song) = opened {
        let total_floats: usize = song
            .module()
            .instruments()
            .iter()
            .flat_map(|i| i.samples().iter())
            .map(|s| s.data().len() + s.right_data().map_or(0, <[f32]>::len))
            .sum();
        assert!(
            total_floats <= bytes.len().saturating_mul(8),
            "total_floats={total_floats} exceeded 8x file len {}",
            bytes.len()
        );
        assert!(
            song.warnings()
                .iter()
                .any(|w| matches!(w, ParseWarning::Truncated { .. })),
            "expected truncation warning once budget is exhausted"
        );
    }
}

#[test]
fn subsong_discovery_caps_at_255_on_alternating_end_markers() {
    let mut orders = Vec::with_capacity(600);
    for _ in 0..300 {
        orders.push(0_u8);
        orders.push(255_u8);
    }
    let bytes = s3m_with_orders(&orders);
    let opened = Song::open(&bytes);
    assert!(opened.is_ok());
    if let Ok(song) = opened {
        assert_eq!(song.song_count(), 255);
    }
}

#[cfg(feature = "test-api")]
#[test]
fn pass_measurement_bounds_total_snapshot_played_bytes() {
    use core::num::NonZeroU64;
    use lighttracker_engine::{OplTables, SnapshotInterval, measure_pass_with_interval};
    use std::sync::Arc;

    let orders = vec![0_u8; 256];
    let bytes = s3m_with_orders(&orders);
    let opened = Song::open(&bytes);
    assert!(opened.is_ok());
    if let Ok(song) = opened {
        let module = Arc::clone(song.module());
        let opl = Arc::new(OplTables::new());
        let tiny = NonZeroU64::new(64).map_or(SnapshotInterval::None, SnapshotInterval::Frames);
        let timeline = measure_pass_with_interval(module, opl, 48_000.0, tiny);
        let total_played_bytes: usize = timeline
            .snapshots()
            .iter()
            .map(|snap| snap.played.len())
            .sum();
        assert!(
            total_played_bytes <= 16 * 1024 * 1024,
            "snapshot played bytes {total_played_bytes} exceeded 16 MiB cap"
        );
    }
}
