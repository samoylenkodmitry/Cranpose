// `fonts` as one collection file. Each table directory gives the
// places of its tables from the start of the file.
pub(crate) fn collection(fonts: Vec<Vec<u8>>) -> Vec<u8> {
    let u32_at = |font: &[u8], at: usize| {
        u32::from_be_bytes(font[at..at + 4].try_into().expect("four bytes"))
    };
    let count = u32::try_from(fonts.len()).expect("a few fonts");
    let mut header = [
        &b"ttcf"[..],
        &0x0001_0000_u32.to_be_bytes(),
        &count.to_be_bytes(),
    ]
    .concat();
    let mut start = u32::try_from(header.len()).expect("a short header") + 4 * count;
    let mut body = Vec::new();
    for mut font in fonts {
        header.extend(start.to_be_bytes());
        let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
        for table in 0..tables {
            let at = 12 + 16 * table + 8;
            let moved = u32_at(&font, at) + start;
            font[at..at + 4].copy_from_slice(&moved.to_be_bytes());
        }
        font.resize(font.len().next_multiple_of(4), 0);
        start += u32::try_from(font.len()).expect("a small font");
        body.extend(font);
    }
    header.extend(body);
    header
}
