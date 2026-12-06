use std::collections::BTreeSet;
use std::error::Error;

use lighttracker_engine::{ChannelCount, Engine, EngineView, PlaybackMode, Song};

type TestResult = Result<(), Box<dyn Error>>;

const SAMPLE_RATE: f64 = 48_000.0;
const END: u8 = 0xff;

#[expect(
    clippy::as_conversions,
    reason = "frame counts in these tests stay well below 2^53 where u64 -> f64 is exact"
)]
fn frames_to_secs(frames: u64) -> f64 {
    (frames as f64) / SAMPLE_RATE
}

fn put_u16_le(buf: &mut [u8], off: usize, val: u16) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&val.to_le_bytes());
    }
}

fn put_u32_le(buf: &mut [u8], off: usize, val: u32) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        dst.copy_from_slice(&val.to_le_bytes());
    }
}

fn put_bytes(buf: &mut [u8], off: usize, src: &[u8]) {
    if let Some(dst) = buf.get_mut(off..off + src.len()) {
        dst.copy_from_slice(src);
    }
}

fn put_u8(buf: &mut [u8], off: usize, val: u8) {
    if let Some(slot) = buf.get_mut(off) {
        *slot = val;
    }
}

fn pad16(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(16) {
        buf.push(0);
    }
}

#[derive(Clone, Copy)]
struct EffEdit {
    pat: usize,
    row: usize,
    ch: usize,
    eff: u8,
    param: u8,
}

const fn e(pat: usize, row: usize, ch: usize, eff: u8, param: u8) -> EffEdit {
    EffEdit {
        pat,
        row,
        ch,
        eff,
        param,
    }
}

fn build_xm(
    song_len: usize,
    restart_order: u16,
    table_entries: &[u8],
    num_pats: usize,
    edits: &[EffEdit],
) -> Vec<u8> {
    let channels = 2_usize;
    let mut out = vec![0_u8; 336];
    put_bytes(&mut out, 0, b"Extended Module: ");
    put_bytes(&mut out, 17, b"loop-count-xm");
    put_u8(&mut out, 37, 0x1a);
    put_u16_le(&mut out, 58, 0x0104);
    put_u32_le(&mut out, 60, 276);
    put_u16_le(&mut out, 64, u16::try_from(song_len).unwrap_or(1));
    put_u16_le(&mut out, 66, restart_order);
    put_u16_le(&mut out, 68, u16::try_from(channels).unwrap_or(2));
    put_u16_le(&mut out, 70, u16::try_from(num_pats).unwrap_or(1));
    put_u16_le(&mut out, 72, 0);
    put_u16_le(&mut out, 74, 1);
    put_u16_le(&mut out, 76, 6);
    put_u16_le(&mut out, 78, 125);
    put_bytes(&mut out, 80, table_entries);

    for pat_idx in 0..num_pats {
        let has_any_edit = edits.iter().any(|ed| ed.pat == pat_idx);
        let mut packed = Vec::new();
        if has_any_edit {
            for row in 0..64_usize {
                for ch in 0..channels {
                    let (eff, param) = edits
                        .iter()
                        .find(|ed| ed.pat == pat_idx && ed.row == row && ed.ch == ch)
                        .map_or((0_u8, 0_u8), |ed| (ed.eff, ed.param));
                    let mut mask = 0x80_u8;
                    if eff != 0 {
                        mask |= 0x08;
                    }
                    if param != 0 {
                        mask |= 0x10;
                    }
                    packed.push(mask);
                    if eff != 0 {
                        packed.push(eff);
                    }
                    if param != 0 {
                        packed.push(param);
                    }
                }
            }
        }
        let mut hdr = [0_u8; 9];
        put_u32_le(&mut hdr, 0, 9);
        put_u16_le(&mut hdr, 5, 64);
        put_u16_le(&mut hdr, 7, u16::try_from(packed.len()).unwrap_or(0));
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&packed);
    }
    out
}

fn build_s3m(orders: &[u8], num_pats: usize, edits: &[EffEdit]) -> Vec<u8> {
    let ord_num = orders.len();
    let mut out = vec![0_u8; 96 + ord_num + num_pats * 2];
    put_bytes(&mut out, 0, b"loop-count-s3m");
    put_u8(&mut out, 28, 0x1a);
    put_u8(&mut out, 29, 16);
    put_u16_le(&mut out, 32, u16::try_from(ord_num).unwrap_or(0));
    put_u16_le(&mut out, 34, 0);
    put_u16_le(&mut out, 36, u16::try_from(num_pats).unwrap_or(0));
    put_u16_le(&mut out, 40, 0x1320);
    put_u16_le(&mut out, 42, 2);
    put_bytes(&mut out, 44, b"SCRM");
    put_u8(&mut out, 48, 64);
    put_u8(&mut out, 49, 6);
    put_u8(&mut out, 50, 125);
    put_u8(&mut out, 51, 0xb0);
    for ch in 0..32_usize {
        put_u8(
            &mut out,
            64 + ch,
            if ch < 2 {
                u8::try_from(ch).unwrap_or(0)
            } else {
                255
            },
        );
    }
    put_bytes(&mut out, 96, orders);

    let pat_ptr_off = 96 + ord_num;
    pad16(&mut out);

    for pat_idx in 0..num_pats {
        let pat_off = out.len();
        put_u16_le(
            &mut out,
            pat_ptr_off + pat_idx * 2,
            u16::try_from(pat_off / 16).unwrap_or(0),
        );
        let mut packed = Vec::new();
        for row in 0..64_usize {
            for ch in 0..2_usize {
                if let Some(ed) = edits
                    .iter()
                    .find(|ed| ed.pat == pat_idx && ed.row == row && ed.ch == ch)
                {
                    packed.push(0x80 | u8::try_from(ch).unwrap_or(0));
                    packed.push(ed.eff);
                    packed.push(ed.param);
                }
            }
            packed.push(0);
        }
        let total_len = u16::try_from(2 + packed.len()).unwrap_or(u16::MAX);
        out.extend_from_slice(&total_len.to_le_bytes());
        out.extend_from_slice(&packed);
        pad16(&mut out);
    }
    out
}

fn render_frames(engine: &mut Engine, total_frames: usize) -> TestResult {
    let mut left = vec![0.0_f32; 4096];
    let mut right = vec![0.0_f32; 4096];
    let mut done = 0_usize;
    while done < total_frames {
        let step = (total_frames - done).min(left.len());
        engine.render(&mut left, &mut right, step, 0)?;
        done += step;
    }
    Ok(())
}

fn render_stepped<F>(
    engine: &mut Engine,
    channels: ChannelCount,
    total_frames: usize,
    chunk: usize,
    mut inspect: F,
) -> TestResult
where
    F: FnMut(usize, &Engine, &EngineView),
{
    let mut left = vec![0.0_f32; chunk];
    let mut right = vec![0.0_f32; chunk];
    let mut view = EngineView::empty(channels);
    let mut done = 0_usize;
    while done < total_frames {
        let step = (total_frames - done).min(chunk);
        engine.render(&mut left, &mut right, step, 0)?;
        done += step;
        engine.view_into(&mut view);
        assert_eq!(engine.loop_count(), view.loop_count);
        inspect(done, engine, &view);
    }
    Ok(())
}

#[test]
fn pattern_loops_never_increment_loop_count() -> TestResult {
    // XM E60 (row 4) .. E63 (row 7): repeat 3x.
    let xm = build_xm(
        1,
        0,
        &[0],
        1,
        &[e(0, 4, 0, 0x0e, 0x60), e(0, 7, 0, 0x0e, 0x63)],
    );
    let song_xm = Song::open(&xm)?;
    let pass_xm = song_xm.measure_pass(SAMPLE_RATE);
    let pass_frames_xm = usize::try_from(pass_xm.frames())?;

    let mut eng_xm = song_xm.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut saw_row4_repeat = false;
    let mut prev_row = 0_usize;
    render_stepped(
        &mut eng_xm,
        song_xm.module().channels(),
        pass_frames_xm * 3 + 9600,
        960,
        |done, eng, view| {
            if done < pass_frames_xm && view.row == 4 && prev_row == 7 {
                saw_row4_repeat = true;
                assert_eq!(
                    eng.loop_count(),
                    0,
                    "XM E6x pattern loop must not increment loop_count"
                );
            }
            prev_row = view.row;
        },
    )?;
    assert!(saw_row4_repeat, "XM E6x pattern loop should have executed");
    assert_eq!(eng_xm.loop_count(), 3);

    // S3M SB0 (row 4) .. SB3 (row 7); effect 19 = 'S'.
    let s3m = build_s3m(&[0, END], 1, &[e(0, 4, 0, 19, 0xb0), e(0, 7, 0, 19, 0xb3)]);
    let song_s3m = Song::open(&s3m)?;
    let pass_s3m = song_s3m.measure_pass(SAMPLE_RATE);
    let pass_frames_s3m = usize::try_from(pass_s3m.frames())?;

    let mut eng_s3m = song_s3m.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut saw_s3m_repeat = false;
    let mut prev_s3m_row = 0_usize;
    render_stepped(
        &mut eng_s3m,
        song_s3m.module().channels(),
        pass_frames_s3m * 3 + 9600,
        960,
        |done, eng, view| {
            if done < pass_frames_s3m && view.row == 4 && prev_s3m_row == 7 {
                saw_s3m_repeat = true;
                assert_eq!(
                    eng.loop_count(),
                    0,
                    "S3M SBx pattern loop must not increment loop_count"
                );
            }
            prev_s3m_row = view.row;
        },
    )?;
    assert!(saw_s3m_repeat, "S3M SBx pattern loop should have executed");
    assert_eq!(eng_s3m.loop_count(), 3);
    Ok(())
}

#[test]
fn multi_song_later_subsongs_stay_inside_own_rows_and_count_wraps() -> TestResult {
    // 3 sub-songs: [0], [1, 2] (pat 2 row 15 jumps to order 0 via B00), [3].
    let bytes = build_s3m(&[0, END, 1, 2, END, 3, END], 4, &[e(2, 15, 0, 2, 0)]);
    let song = Song::open(&bytes)?;
    assert_eq!(song.song_count(), 3);
    let chans = song.module().channels();

    for subsong in [1_usize, 2] {
        let mut pass_eng =
            song.engine_for_subsong(subsong, SAMPLE_RATE, PlaybackMode::Pass, None)?;
        let mut own_rows = BTreeSet::new();
        let mut view = EngineView::empty(chans);
        let mut left = vec![0.0_f32; 960];
        let mut right = vec![0.0_f32; 960];
        let mut pass_frames = 0_usize;
        while !pass_eng.ended() {
            pass_eng.render(&mut left, &mut right, 960, 0)?;
            pass_eng.view_into(&mut view);
            assert_eq!(pass_eng.loop_count(), 0);
            assert_eq!(view.loop_count, 0);
            if !view.ended {
                own_rows.insert((view.order, view.row));
                pass_frames += 960;
            }
        }
        assert!(!own_rows.is_empty());
        assert!(
            !own_rows.iter().any(|&(o, _)| o == 0),
            "subsong {subsong} must never play Song 0 order 0"
        );

        let start_ord = song.subsong_start_order(subsong)?;
        let mut loop_eng =
            song.engine_for_subsong(subsong, SAMPLE_RATE, PlaybackMode::Loop, None)?;
        let mut seen_wraps = 0_u64;
        let mut last_pos: Option<(usize, usize)> = None;
        render_stepped(
            &mut loop_eng,
            chans,
            pass_frames * 3 + 19_200,
            960,
            |_done, eng, v| {
                assert!(
                    own_rows.contains(&(v.order, v.row)),
                    "subsong {subsong} played foreign row ({}, {})",
                    v.order,
                    v.row
                );
                if let Some(prev) = last_pos
                    && prev != (v.order, v.row)
                    && v.order == start_ord
                    && v.row == 0
                {
                    seen_wraps += 1;
                    assert_eq!(eng.loop_count(), seen_wraps);
                }
                last_pos = Some((v.order, v.row));
            },
        )?;
        assert!(
            loop_eng.loop_count() >= 3,
            "subsong {subsong} should complete at least 3 loop wraps, got {}",
            loop_eng.loop_count()
        );
    }
    Ok(())
}

#[test]
fn unplayed_restart_order_does_not_increment_until_repeat() -> TestResult {
    // B02 at (0, 63) skips order 1: pass plays 0 -> 2 -> restart(1) -> repeats (2, 0) at 23.04 s;
    // subsequent [2 -> 1] cycle is 15.36 s -> second wrap at 38.40 s.
    let bytes = build_xm(3, 1, &[0, 1, 2], 3, &[e(0, 63, 0, 0x0b, 2)]);
    let song = Song::open(&bytes)?;
    let pass = song.measure_pass(SAMPLE_RATE);
    let pass_secs = frames_to_secs(pass.frames());
    assert!(
        (pass_secs - 23.04).abs() < 0.01,
        "expected 23.04 s, got {pass_secs}"
    );

    let mut eng = song.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut saw_order1_row0_at_zero = false;
    let mut first_wrap_sec = None;
    let mut second_wrap_sec = None;
    render_stepped(
        &mut eng,
        song.module().channels(),
        55 * 48_000,
        960,
        |done, engine, view| {
            let sec = frames_to_secs(u64::try_from(done).unwrap_or(0));
            if view.order == 1 && view.row == 0 && engine.loop_count() == 0 {
                saw_order1_row0_at_zero = true;
            }
            if engine.loop_count() == 1 && first_wrap_sec.is_none() {
                first_wrap_sec = Some(sec);
                assert_eq!((view.order, view.row), (2, 0));
            }
            if engine.loop_count() == 2 && second_wrap_sec.is_none() {
                second_wrap_sec = Some(sec);
                assert_eq!((view.order, view.row), (2, 0));
            }
        },
    )?;
    assert!(
        saw_order1_row0_at_zero,
        "entering unplayed restart_order (1, 0) must keep loop_count == 0"
    );
    let t1 = first_wrap_sec.ok_or("missing first wrap")?;
    let t2 = second_wrap_sec.ok_or("missing second wrap")?;
    assert!(
        (t1 - 23.04).abs() < 0.05,
        "first wrap expected ~23.04 s, got {t1}"
    );
    assert!(
        (t2 - 38.40).abs() < 0.05,
        "second wrap expected ~38.40 s, got {t2}"
    );
    Ok(())
}

#[test]
fn mid_order_continuation_and_mid_order_wrap() -> TestResult {
    // Case A: D32 at (0, 10) -> unplayed (0, 32..=63) -> wraps to (0, 0) at 5.16 s, 10.32 s.
    let single = build_xm(1, 0, &[0], 1, &[e(0, 10, 0, 0x0d, 0x32)]);
    let song_a = Song::open(&single)?;
    let mut eng_a = song_a.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut saw_row32_at_zero = false;
    let mut wrap1_a = None;
    let mut wrap2_a = None;
    render_stepped(
        &mut eng_a,
        song_a.module().channels(),
        12 * 48_000,
        960,
        |done, engine, view| {
            let sec = frames_to_secs(u64::try_from(done).unwrap_or(0));
            if view.order == 0 && view.row == 32 && engine.loop_count() == 0 {
                saw_row32_at_zero = true;
            }
            if engine.loop_count() == 1 && wrap1_a.is_none() {
                wrap1_a = Some(sec);
                assert_eq!((view.order, view.row), (0, 0));
            }
            if engine.loop_count() == 2 && wrap2_a.is_none() {
                wrap2_a = Some(sec);
                assert_eq!((view.order, view.row), (0, 0));
            }
        },
    )?;
    assert!(saw_row32_at_zero);
    let t1_a = wrap1_a.ok_or("missing wrap 1")?;
    let t2_a = wrap2_a.ok_or("missing wrap 2")?;
    assert!((t1_a - 5.16).abs() < 0.05, "expected ~5.16 s, got {t1_a}");
    assert!((t2_a - 10.32).abs() < 0.05, "expected ~10.32 s, got {t2_a}");

    // Case B: B00 + D16 at (1, 63) -> wraps to (0, 16) at 15.36 s, then 112-row cycle at 28.80 s.
    let mid_wrap = build_xm(
        2,
        0,
        &[0, 1],
        2,
        &[e(1, 63, 0, 0x0b, 0), e(1, 63, 1, 0x0d, 0x16)],
    );
    let song_b = Song::open(&mid_wrap)?;
    let mut eng_b = song_b.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut wrap1_b = None;
    let mut wrap2_b = None;
    render_stepped(
        &mut eng_b,
        song_b.module().channels(),
        32 * 48_000,
        960,
        |done, engine, view| {
            let sec = frames_to_secs(u64::try_from(done).unwrap_or(0));
            if engine.loop_count() == 1 && wrap1_b.is_none() {
                wrap1_b = Some(sec);
                assert_eq!((view.order, view.row), (0, 16));
            }
            if engine.loop_count() == 2 && wrap2_b.is_none() {
                wrap2_b = Some(sec);
                assert_eq!((view.order, view.row), (0, 16));
            }
        },
    )?;
    let t1_b = wrap1_b.ok_or("missing wrap 1 on mid-order wrap")?;
    let t2_b = wrap2_b.ok_or("missing wrap 2 on mid-order wrap")?;
    assert!((t1_b - 15.36).abs() < 0.05, "expected ~15.36 s, got {t1_b}");
    assert!((t2_b - 28.80).abs() < 0.05, "expected ~28.80 s, got {t2_b}");
    Ok(())
}

#[test]
fn backward_seeks_reset_loop_count_to_zero() -> TestResult {
    let bytes = build_xm(2, 0, &[0, 1], 2, &[]);
    let song = Song::open(&bytes)?;
    let pass_frames = usize::try_from(song.measure_pass(SAMPLE_RATE).frames())?;
    let mut eng = song.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut view = EngineView::empty(song.module().channels());

    render_frames(&mut eng, pass_frames * 2 + 10_000)?;
    eng.view_into(&mut view);
    assert_eq!(eng.loop_count(), 2);
    assert_eq!(view.loop_count, 2);

    eng.seek(0, 4);
    eng.view_into(&mut view);
    assert_eq!(eng.loop_count(), 0);
    assert_eq!(view.loop_count, 0);

    render_frames(&mut eng, pass_frames + 10_000)?;
    eng.view_into(&mut view);
    assert_eq!(eng.loop_count(), 1);
    assert_eq!(view.loop_count, 1);

    eng.seek_frame(0.0);
    eng.view_into(&mut view);
    assert_eq!(eng.loop_count(), 0);
    assert_eq!(view.loop_count, 0);

    // Unreached order 1 (pat 0 loops via B00): seek resets count, leaving list increments.
    let unreached = build_xm(2, 0, &[0, 1], 2, &[e(0, 63, 0, 0x0b, 0)]);
    let song_u = Song::open(&unreached)?;
    let mut eng_u = song_u.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    render_frames(&mut eng_u, 16 * 48_000)?;
    assert_eq!(eng_u.loop_count(), 2);
    eng_u.seek(1, 0);
    assert_eq!(eng_u.loop_count(), 0);
    render_frames(&mut eng_u, 8 * 48_000)?;
    assert_eq!(eng_u.loop_count(), 1);
    Ok(())
}

#[test]
fn mode_switches_leave_loop_count_unchanged() -> TestResult {
    let bytes = build_xm(1, 0, &[0], 1, &[]);
    let song = Song::open(&bytes)?;
    let pass_frames = usize::try_from(song.measure_pass(SAMPLE_RATE).frames())?;
    let mut view = EngineView::empty(song.module().channels());

    let mut eng_a = song.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    render_frames(&mut eng_a, pass_frames * 2 + 57_600)?;
    assert_eq!(eng_a.loop_count(), 2);
    eng_a.set_mode(PlaybackMode::Pass);
    assert_eq!(eng_a.loop_count(), 2);
    render_frames(&mut eng_a, 28_800)?;
    assert!(!eng_a.ended());
    assert_eq!(eng_a.loop_count(), 2);
    eng_a.set_mode(PlaybackMode::Loop);
    assert_eq!(eng_a.loop_count(), 2);
    render_frames(&mut eng_a, pass_frames)?;
    eng_a.view_into(&mut view);
    assert_eq!(eng_a.loop_count(), 3);
    assert_eq!(view.loop_count, 3);

    let mut eng_b = song.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    render_frames(&mut eng_b, pass_frames * 2 + 57_600)?;
    assert_eq!(eng_b.loop_count(), 2);
    eng_b.set_mode(PlaybackMode::Pass);
    render_frames(&mut eng_b, pass_frames * 2)?;
    assert!(eng_b.ended());
    assert_eq!(eng_b.loop_count(), 2);
    eng_b.set_mode(PlaybackMode::Loop);
    assert!(eng_b.ended());
    eng_b.view_into(&mut view);
    assert_eq!(eng_b.loop_count(), 2);
    assert_eq!(view.loop_count, 2);
    Ok(())
}

#[cfg(feature = "test-api")]
#[test]
fn pass_cap_increments_once_at_3600s_for_song0_and_later_song() -> TestResult {
    // A1F (speed 31) + T20 (tempo 32): 155 s/order x 25 = 3,875 s > 3,600 s cap.
    let edits = [e(0, 0, 0, 1, 31), e(0, 0, 1, 20, 32)];
    let mut single_orders: Vec<u8> = (0..25_u8).collect();
    single_orders.push(END);
    let song0_bytes = build_s3m(&single_orders, 25, &edits);
    let song0 = Song::open(&song0_bytes)?;
    let mut eng0 = song0.engine(SAMPLE_RATE, PlaybackMode::Loop, None);
    let mut view = EngineView::empty(song0.module().channels());

    let mut elapsed_frames: u64 = 0;
    let mut crossed_at_sec = None;
    let mut rows_after_cross = 0_usize;
    let mut last_row = (0_usize, 0_usize);
    let mut second_wrap_seen = false;
    for _ in 0..120_000_usize {
        let frames = u64::from(eng0.advance_tick());
        elapsed_frames = elapsed_frames.saturating_add(frames);
        eng0.view_into(&mut view);
        assert_eq!(eng0.loop_count(), view.loop_count);
        let pos = (view.order, view.row);
        if crossed_at_sec.is_none() {
            if eng0.loop_count() == 1 {
                crossed_at_sec = Some(frames_to_secs(elapsed_frames));
                last_row = pos;
            }
        } else {
            if pos != last_row {
                last_row = pos;
                rows_after_cross += 1;
                if rows_after_cross <= 10 {
                    assert_eq!(
                        eng0.loop_count(),
                        1,
                        "Song 0 must not increment loop_count on every row after 3,600 s"
                    );
                }
            }
            if eng0.loop_count() == 2 {
                second_wrap_seen = true;
                break;
            }
        }
    }
    let cross0 = crossed_at_sec.ok_or("Song 0 never crossed 3,600 s")?;
    assert!(
        (cross0 - 3_600.0).abs() < 5.0,
        "Song 0 wrap expected ~3,600 s, got {cross0}"
    );
    assert!(
        second_wrap_seen,
        "Song 0 should wrap a second time on repeat"
    );

    let mut multi_orders = vec![0_u8, END];
    for p in 1..=25_u8 {
        multi_orders.push(p);
    }
    multi_orders.push(END);
    let multi_edits = [e(1, 0, 0, 1, 31), e(1, 0, 1, 20, 32)];
    let multi_bytes = build_s3m(&multi_orders, 26, &multi_edits);
    let multi_song = Song::open(&multi_bytes)?;
    assert_eq!(multi_song.song_count(), 2);
    let start1 = multi_song.subsong_start_order(1)?;
    let mut eng1 = multi_song.engine_for_subsong(1, SAMPLE_RATE, PlaybackMode::Loop, None)?;

    let mut elapsed1: u64 = 0;
    let mut wrap1_sec = None;
    let mut wrap2_sec = None;
    let mut rows_after1 = 0_usize;
    let mut prev1 = (start1, 0_usize);
    for _ in 0..200_000_usize {
        let frames = u64::from(eng1.advance_tick());
        elapsed1 = elapsed1.saturating_add(frames);
        eng1.view_into(&mut view);
        assert_eq!(eng1.loop_count(), view.loop_count);
        let pos = (view.order, view.row);
        if wrap1_sec.is_none() {
            if eng1.loop_count() == 1 {
                wrap1_sec = Some(frames_to_secs(elapsed1));
                assert_eq!(
                    pos,
                    (start1, 0),
                    "Song 1 must restart at its start order on 3,600 s cap"
                );
                prev1 = pos;
            }
        } else {
            if pos != prev1 {
                prev1 = pos;
                rows_after1 += 1;
                if rows_after1 <= 10 {
                    assert_eq!(eng1.loop_count(), 1);
                }
            }
            if eng1.loop_count() == 2 {
                wrap2_sec = Some(frames_to_secs(elapsed1));
                assert_eq!(pos, (start1, 0));
                break;
            }
        }
    }
    let w1 = wrap1_sec.ok_or("Song 1 never hit first 3,600 s wrap")?;
    let w2 = wrap2_sec.ok_or("Song 1 never hit second 3,600 s wrap")?;
    assert!(
        (w1 - 3_600.0).abs() < 5.0,
        "Song 1 wrap 1 expected ~3,600 s, got {w1}"
    );
    assert!(
        (w2 - 7_200.0).abs() < 10.0,
        "Song 1 wrap 2 expected ~7,200 s, got {w2}"
    );
    Ok(())
}
