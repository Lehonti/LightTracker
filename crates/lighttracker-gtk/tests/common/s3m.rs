fn copy_truncated(dst: &mut [u8], src: &[u8]) {
    for (slot, &byte) in dst.iter_mut().zip(src.iter()) {
        *slot = byte;
    }
}

fn patch_u16_le(buf: &mut [u8], offset: usize, value: u16) {
    if let Some(slot) = buf.get_mut(offset..offset.saturating_add(2)) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

// 12 ch stereo / 4 ch mono, even order count >= 2, looped saw/square voices; pat 0 row 0 ch 0 = C-3 + A04.
pub fn build_showcase_s3m(
    title: &str,
    tracker: u16,
    orders: usize,
    stereo: bool,
    first_instrument: &str,
) -> Vec<u8> {
    let order_count = orders.max(2) + (orders.max(2) % 2);
    let ins_count: usize = 2;
    let pat_count: usize = 2;

    let mut buf = Vec::new();
    let mut title_field = [0_u8; 28];
    if let Some(dst) = title_field.get_mut(..27) {
        copy_truncated(dst, title.as_bytes());
    }
    buf.extend_from_slice(&title_field);
    buf.push(0x1a);
    buf.push(16);
    buf.extend_from_slice(&[0, 0]);
    buf.extend_from_slice(&u16::try_from(order_count).unwrap_or(2).to_le_bytes());
    buf.extend_from_slice(&u16::try_from(ins_count).unwrap_or(2).to_le_bytes());
    buf.extend_from_slice(&u16::try_from(pat_count).unwrap_or(2).to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&tracker.to_le_bytes());
    buf.extend_from_slice(&2_u16.to_le_bytes());
    buf.extend_from_slice(b"SCRM");
    buf.push(64);
    buf.push(4);
    buf.push(125);
    buf.push(if stereo { 0xc0 } else { 0x20 });
    buf.push(16);
    buf.push(if stereo { 0xfc } else { 0x00 });
    buf.extend_from_slice(&[0_u8; 10]);

    let mut channels = [0xff_u8; 32];
    let active_channels: &[u8] = if stereo {
        &[0, 8, 1, 9, 2, 10, 3, 11, 4, 12, 5, 13]
    } else {
        &[0, 8, 1, 9]
    };
    copy_truncated(&mut channels, active_channels);
    buf.extend_from_slice(&channels);

    for idx in 0..order_count {
        buf.push(u8::try_from(idx % pat_count).unwrap_or(0));
    }

    let ins_ptr_at = buf.len();
    buf.resize(buf.len() + ins_count * 2, 0);
    let pat_ptr_at = buf.len();
    buf.resize(buf.len() + pat_count * 2, 0);

    if stereo {
        let mut pans = [0_u8; 32];
        let active_pans = [
            0x22_u8, 0x2d, 0x24, 0x2b, 0x26, 0x29, 0x27, 0x29, 0x25, 0x2b, 0x23, 0x2d,
        ];
        copy_truncated(&mut pans, &active_pans);
        buf.extend_from_slice(&pans);
    }

    let pad16 = |out: &mut Vec<u8>| {
        let rem = out.len() % 16;
        if rem != 0 {
            out.resize(out.len() + (16 - rem), 0);
        }
    };

    let mut ins_header_positions = Vec::with_capacity(ins_count);
    let ins_specs = [(first_instrument, 16_726_u32), ("Bass Saw", 11_025_u32)];
    for (i, &(name, c2spd)) in ins_specs.iter().enumerate() {
        pad16(&mut buf);
        let hdr_at = buf.len();
        ins_header_positions.push(hdr_at);
        let para = u16::try_from(hdr_at / 16).unwrap_or(0);
        patch_u16_le(&mut buf, ins_ptr_at + i * 2, para);

        buf.push(1);
        buf.extend_from_slice(&[0_u8; 12]);
        buf.extend_from_slice(&[0_u8; 3]);
        buf.extend_from_slice(&64_u32.to_le_bytes());
        buf.extend_from_slice(&0_u32.to_le_bytes());
        buf.extend_from_slice(&64_u32.to_le_bytes());
        buf.push(64);
        buf.push(0);
        buf.push(0);
        buf.push(1);
        buf.extend_from_slice(&c2spd.to_le_bytes());
        buf.extend_from_slice(&[0_u8; 12]);
        let mut name_field = [0_u8; 28];
        if let Some(dst) = name_field.get_mut(..27) {
            copy_truncated(dst, name.as_bytes());
        }
        buf.extend_from_slice(&name_field);
        buf.extend_from_slice(b"SCRS");
    }

    for (i, &hdr_at) in ins_header_positions.iter().enumerate() {
        pad16(&mut buf);
        let data_para = buf.len() / 16;
        if let Some(slot) = buf.get_mut(hdr_at.saturating_add(13)) {
            *slot = u8::try_from((data_para >> 16) & 0xff).unwrap_or(0);
        }
        let low = u16::try_from(data_para & 0xffff).unwrap_or(0);
        patch_u16_le(&mut buf, hdr_at.saturating_add(14), low);
        for frame in 0_u8..64 {
            let sample = if i == 0 {
                64_u8.saturating_add(frame.saturating_mul(2))
            } else if frame < 32 {
                192
            } else {
                64
            };
            buf.push(sample);
        }
    }

    let scale = [0_u8, 3, 5, 7, 10, 7, 5, 3];
    for pat in 0..pat_count {
        pad16(&mut buf);
        let pat_at = buf.len();
        let para = u16::try_from(pat_at / 16).unwrap_or(0);
        patch_u16_le(&mut buf, pat_ptr_at + pat * 2, para);

        let mut packed = Vec::new();
        for row in 0_usize..64 {
            if row == 0 {
                packed.extend_from_slice(&[0x20 | 0x40 | 0x80, 0x30, 1, 52, 1, 0x04]);
                packed.extend_from_slice(&[1 | 0x20 | 0x40, 0x37, 2, 46]);
            } else if row % 4 == 0 {
                let semi = scale
                    .get((row / 4 + pat * 2) % scale.len())
                    .copied()
                    .unwrap_or(0);
                let note0 = 0x30 | semi;
                let note1 = 0x30 | ((semi + 7) % 12);
                packed.extend_from_slice(&[0x20 | 0x40, note0, 1, 50]);
                packed.extend_from_slice(&[1 | 0x20 | 0x40, note1, 2, 44]);
            }
            packed.push(0x00);
        }
        let len = u16::try_from(packed.len().saturating_add(2)).unwrap_or(2);
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(&packed);
    }

    buf
}
