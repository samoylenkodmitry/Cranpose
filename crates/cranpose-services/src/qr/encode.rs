/// A rendered square QR symbol matrix (`true` = dark module).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    size: usize,
    modules: Vec<bool>,
}

impl QrMatrix {
    /// Encodes `data` as a byte-mode QR code at error correction level M (versions 1–6).
    ///
    /// Returns `None` if `data` exceeds version 6-M capacity (106 bytes).
    #[must_use]
    pub fn encode(data: &[u8]) -> Option<Self> {
        let spec = VERSION_SPECS.iter().find(|s| s.max_bytes >= data.len())?;
        let size = 17 + 4 * usize::from(spec.version);
        let codewords = build_codewords(data, spec);
        let base = BaseGrid::new(size, spec.alignment);
        let mut best_modules = Vec::new();
        let mut best_penalty = u32::MAX;
        for mask in 0..8u8 {
            let mut grid = base.clone();
            grid.place_data(&codewords, mask);
            grid.place_format_info(mask);
            let penalty = grid.penalty();
            if penalty < best_penalty {
                best_penalty = penalty;
                best_modules = grid.modules;
            }
        }
        Some(Self {
            size,
            modules: best_modules,
        })
    }

    /// Side length of the square matrix in modules (excluding quiet zone).
    #[must_use]
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Whether the module at `(x, y)` is dark.
    #[must_use]
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules
            .get(y * self.size + x)
            .copied()
            .unwrap_or(false)
    }
}

struct VersionSpec {
    version: u8,
    max_bytes: usize,
    data_codewords: usize,
    ec_per_block: usize,
    blocks: usize,
    alignment: &'static [usize],
}

// ISO/IEC 18004 Table 7 & 9 for error correction level M (versions 1..=6).
const VERSION_SPECS: [VersionSpec; 6] = [
    VersionSpec {
        version: 1,
        max_bytes: 14,
        data_codewords: 16,
        ec_per_block: 10,
        blocks: 1,
        alignment: &[],
    },
    VersionSpec {
        version: 2,
        max_bytes: 26,
        data_codewords: 28,
        ec_per_block: 16,
        blocks: 1,
        alignment: &[6, 18],
    },
    VersionSpec {
        version: 3,
        max_bytes: 42,
        data_codewords: 44,
        ec_per_block: 26,
        blocks: 1,
        alignment: &[6, 22],
    },
    VersionSpec {
        version: 4,
        max_bytes: 62,
        data_codewords: 64,
        ec_per_block: 18,
        blocks: 2,
        alignment: &[6, 26],
    },
    VersionSpec {
        version: 5,
        max_bytes: 84,
        data_codewords: 86,
        ec_per_block: 24,
        blocks: 2,
        alignment: &[6, 30],
    },
    VersionSpec {
        version: 6,
        max_bytes: 106,
        data_codewords: 108,
        ec_per_block: 16,
        blocks: 4,
        alignment: &[6, 34],
    },
];

// Format info BCH(15, 5) XORed with 0x5412 for EC level M (00) and masks 0..=7.
const FORMAT_INFO_M: [u16; 8] = [
    0x5412, 0x5125, 0x5E7C, 0x5B4B, 0x45F9, 0x40CE, 0x4F97, 0x4AA0,
];

fn build_codewords(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut bits = Vec::with_capacity(spec.data_codewords * 8);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len() as u32, 8);
    for &byte in data {
        push_bits(&mut bits, u32::from(byte), 8);
    }
    let total_bits = spec.data_codewords * 8;
    let term = (total_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut bytes = Vec::with_capacity(spec.data_codewords);
    for chunk in bits.as_chunks::<8>().0 {
        let mut b = 0u8;
        for &bit in chunk {
            b = (b << 1) | u8::from(bit);
        }
        bytes.push(b);
    }
    let mut pad_toggle = false;
    while bytes.len() < spec.data_codewords {
        bytes.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }

    let block_data_len = spec.data_codewords / spec.blocks;
    let mut data_blocks = Vec::with_capacity(spec.blocks);
    let mut ec_blocks = Vec::with_capacity(spec.blocks);
    let generator = rs_generator(spec.ec_per_block);
    for chunk in bytes.chunks_exact(block_data_len) {
        data_blocks.push(chunk);
        ec_blocks.push(rs_remainder(chunk, &generator));
    }

    let mut out = Vec::with_capacity(spec.data_codewords + spec.blocks * spec.ec_per_block);
    for i in 0..block_data_len {
        for block in &data_blocks {
            if let Some(&byte) = block.get(i) {
                out.push(byte);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for block in &ec_blocks {
            if let Some(&byte) = block.get(i) {
                out.push(byte);
            }
        }
    }
    out
}

fn push_bits(bits: &mut Vec<bool>, value: u32, count: usize) {
    for shift in (0..count).rev() {
        bits.push(((value >> shift) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], generator: &[u8]) -> Vec<u8> {
    let ec_len = generator.len().saturating_sub(1);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem.first().copied().unwrap_or(0);
        rem.rotate_left(1);
        if let Some(last) = rem.last_mut() {
            *last = 0;
        }
        for (slot, &g) in rem.iter_mut().zip(generator.iter().skip(1)) {
            *slot ^= gf_mul(g, factor);
        }
    }
    rem
}

#[derive(Clone)]
struct BaseGrid {
    size: usize,
    modules: Vec<bool>,
    reserved: Vec<bool>,
}

impl BaseGrid {
    fn new(size: usize, alignment: &[usize]) -> Self {
        let mut grid = Self {
            size,
            modules: vec![false; size * size],
            reserved: vec![false; size * size],
        };
        grid.place_finder(0, 0);
        grid.place_finder(size - 7, 0);
        grid.place_finder(0, size - 7);
        grid.place_timing();
        for &ay in alignment {
            for &ax in alignment {
                if grid.reserved[ay * size + ax] {
                    continue;
                }
                grid.place_alignment(ax, ay);
            }
        }
        // Dark module required by ISO/IEC 18004 Section 7.9.1.
        grid.set_fixed(8, size - 8, true);
        grid.reserve_format_info();
        grid
    }

    fn set_fixed(&mut self, x: usize, y: usize, dark: bool) {
        let idx = y * self.size + x;
        self.modules[idx] = dark;
        self.reserved[idx] = true;
    }

    fn place_finder(&mut self, ox: usize, oy: usize) {
        for dy in 0..9isize {
            for dx in 0..9isize {
                let x = ox as isize + dx - 1;
                let y = oy as isize + dy - 1;
                if x < 0 || y < 0 || x >= self.size as isize || y >= self.size as isize {
                    continue;
                }
                let rx = dx - 1;
                let ry = dy - 1;
                let inside = (0..7).contains(&rx) && (0..7).contains(&ry);
                let dark = inside && {
                    let dist = (rx - 3).abs().max((ry - 3).abs());
                    dist != 2
                };
                self.set_fixed(x as usize, y as usize, dark);
            }
        }
    }

    fn place_alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2..=2isize {
            for dx in -2..=2isize {
                let dark = dx.abs().max(dy.abs()) != 1;
                self.set_fixed(
                    (cx as isize + dx) as usize,
                    (cy as isize + dy) as usize,
                    dark,
                );
            }
        }
    }

    fn place_timing(&mut self) {
        for i in 8..(self.size - 8) {
            let dark = i.is_multiple_of(2);
            self.set_fixed(i, 6, dark);
            self.set_fixed(6, i, dark);
        }
    }

    fn reserve_format_info(&mut self) {
        for i in 0..9 {
            if i != 6 {
                self.reserved[8 * self.size + i] = true;
                self.reserved[i * self.size + 8] = true;
            }
        }
        for i in 0..8 {
            self.reserved[8 * self.size + (self.size - 1 - i)] = true;
            if i < 7 {
                self.reserved[(self.size - 1 - i) * self.size + 8] = true;
            }
        }
    }

    fn place_data(&mut self, codewords: &[u8], mask: u8) {
        let mut bit_idx = 0usize;
        let total_bits = codewords.len() * 8;
        let mut col = self.size as isize - 1;
        let mut upward = true;
        while col >= 0 {
            if col == 6 {
                col -= 1;
            }
            for step in 0..self.size {
                let y = if upward { self.size - 1 - step } else { step };
                for dx in 0..2isize {
                    let x = (col - dx) as usize;
                    let idx = y * self.size + x;
                    if self.reserved[idx] {
                        continue;
                    }
                    let mut dark = false;
                    if bit_idx < total_bits {
                        dark = ((codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0;
                        bit_idx += 1;
                    }
                    if mask_bit(mask, x, y) {
                        dark = !dark;
                    }
                    self.modules[idx] = dark;
                }
            }
            upward = !upward;
            col -= 2;
        }
    }

    fn place_format_info(&mut self, mask: u8) {
        let bits = FORMAT_INFO_M[usize::from(mask)];
        for i in 0..15 {
            let dark = ((bits >> i) & 1) != 0;
            let (x1, y1) = match i {
                0..=5 => (8, i),
                6 => (8, 7),
                7 => (8, 8),
                8 => (7, 8),
                _ => (14 - i, 8),
            };
            self.modules[y1 * self.size + x1] = dark;
            let (x2, y2) = if i < 8 {
                (self.size - 1 - i, 8)
            } else {
                (8, self.size - 15 + i)
            };
            self.modules[y2 * self.size + x2] = dark;
        }
    }

    fn penalty(&self) -> u32 {
        let n = self.size;
        let mut score = 0u32;
        for row in 0..n {
            let mut run = 1u32;
            for col in 1..n {
                if self.modules[row * n + col] == self.modules[row * n + col - 1] {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += run - 2;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += run - 2;
            }
        }
        for col in 0..n {
            let mut run = 1u32;
            for row in 1..n {
                if self.modules[row * n + col] == self.modules[(row - 1) * n + col] {
                    run += 1;
                } else {
                    if run >= 5 {
                        score += run - 2;
                    }
                    run = 1;
                }
            }
            if run >= 5 {
                score += run - 2;
            }
        }
        for y in 0..(n - 1) {
            for x in 0..(n - 1) {
                let c = self.modules[y * n + x];
                if c == self.modules[y * n + x + 1]
                    && c == self.modules[(y + 1) * n + x]
                    && c == self.modules[(y + 1) * n + x + 1]
                {
                    score += 3;
                }
            }
        }
        let dark_count = self.modules.iter().filter(|&&m| m).count() as i32;
        let total = (n * n) as i32;
        let pct = dark_count * 100 / total;
        let k = (pct - 50).abs() / 5;
        score += (k * 10) as u32;
        score
    }
}

fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => ((y / 2) + (x / 3)).is_multiple_of(2),
        5 => ((x * y) % 2) + ((x * y) % 3) == 0,
        6 => (((x * y) % 2) + ((x * y) % 3)).is_multiple_of(2),
        _ => (((x + y) % 2) + ((x * y) % 3)).is_multiple_of(2),
    }
}
