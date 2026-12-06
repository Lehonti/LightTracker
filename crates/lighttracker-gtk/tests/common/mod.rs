pub fn build_two_song_xm() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Extended Module: ");
    let mut title = [b' '; 20];
    title[..9].copy_from_slice(b"Two songs");
    buf.extend_from_slice(&title);
    buf.push(0x1a);
    let mut tracker = [b' '; 20];
    tracker[..19].copy_from_slice(b"FastTracker v2.00  ");
    buf.extend_from_slice(&tracker);
    buf.extend_from_slice(&0x0104_u16.to_le_bytes());
    buf.extend_from_slice(&276_u32.to_le_bytes());
    buf.extend_from_slice(&2_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&4_u16.to_le_bytes());
    buf.extend_from_slice(&2_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&1_u16.to_le_bytes());
    buf.extend_from_slice(&6_u16.to_le_bytes());
    buf.extend_from_slice(&125_u16.to_le_bytes());
    let mut orders = [0_u8; 256];
    orders[1] = 1;
    buf.extend_from_slice(&orders);
    for (rows, jump_back) in [(8_u16, true), (16_u16, false)] {
        let mut packed = Vec::new();
        for r in 0..rows {
            for ch in 0..4_u16 {
                if ch == 0 && r == rows - 1 && jump_back {
                    // B00 jump back to order 0 so order 1 becomes a second sub-song.
                    packed.extend_from_slice(&[0x98, 0x0B, 0x00]);
                } else if ch == 0 && r % 4 == 0 {
                    packed.extend_from_slice(&[0x81, u8::try_from(49 + r).unwrap_or(49)]);
                } else {
                    packed.push(0x80);
                }
            }
        }
        buf.extend_from_slice(&9_u32.to_le_bytes());
        buf.push(0);
        buf.extend_from_slice(&rows.to_le_bytes());
        let packed_len = u16::try_from(packed.len()).unwrap_or(0);
        buf.extend_from_slice(&packed_len.to_le_bytes());
        buf.extend_from_slice(&packed);
    }
    buf
}
