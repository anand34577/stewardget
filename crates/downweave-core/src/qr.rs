//! A small QR code encoder for web addresses: byte mode, error correction
//! level M, versions 1 to 6 (up to 106 bytes).

/// A square of dark and light modules, without the quiet zone around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    pub size: usize,
    dark: Vec<bool>,
}

/// Per version: all codewords, error correction codewords per block, blocks.
const LAYOUT: [(usize, usize, usize); 6] =
    [(26, 10, 1), (44, 16, 1), (70, 26, 1), (100, 18, 2), (134, 24, 2), (172, 16, 4)];

impl QrCode {
    /// Whether the module in column `x`, row `y` is dark.
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x]
    }

    /// `None` when `text` is too long.
    pub fn encode(text: &str) -> Option<Self> {
        let data = text.as_bytes();
        let version = (1..=6).find(|&v| {
            let (all, ec, blocks) = LAYOUT[v - 1];
            data.len() + 2 <= all - ec * blocks
        })?;
        let codewords = codewords(data, LAYOUT[version - 1]);
        let mut grid = Grid::new(version);
        grid.place(&codewords);
        (0..8).map(|mask| grid.masked(mask)).min_by_key(penalty)
    }
}

/// Data, padding and error correction, interleaved as they are drawn.
fn codewords(data: &[u8], (all, ec, blocks): (usize, usize, usize)) -> Vec<u8> {
    let room = all - ec * blocks;
    // The 4-bit mode (0100) and the 8-bit length shift everything by half a byte.
    let mut bits = vec![0x40 | (data.len() as u8) >> 4];
    let mut carry = (data.len() as u8) << 4;
    for &b in data {
        bits.push(carry | b >> 4);
        carry = b << 4;
    }
    bits.push(carry); // its lower half is the terminator
    for pad in [0xEC, 0x11].into_iter().cycle().take(room - bits.len()) {
        bits.push(pad);
    }
    let per_block = room / blocks;
    let parts: Vec<&[u8]> = bits.chunks(per_block).collect();
    let checks: Vec<Vec<u8>> = parts.iter().map(|part| remainder(part, ec)).collect();
    let mut out: Vec<u8> = (0..per_block).flat_map(|i| parts.iter().map(move |p| p[i])).collect();
    out.extend((0..ec).flat_map(|i| checks.iter().map(move |c| c[i])));
    out
}

/// Multiplication in GF(256) modulo x⁸ + x⁴ + x³ + x² + 1.
fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b > 0 {
        if b & 1 == 1 {
            product ^= a;
        }
        a = (a << 1) ^ if a & 0x80 == 0 { 0 } else { 0x1D };
        b >>= 1;
    }
    product
}

/// The Reed–Solomon check bytes of `data`.
fn remainder(data: &[u8], degree: usize) -> Vec<u8> {
    let mut generator = vec![0; degree];
    generator[degree - 1] = 1;
    let mut root = 1;
    for _ in 0..degree {
        for i in 0..degree {
            generator[i] = multiply(generator[i], root) ^ generator.get(i + 1).copied().unwrap_or(0);
        }
        root = multiply(root, 2);
    }
    let mut result = vec![0; degree];
    for &b in data {
        let factor = b ^ result.remove(0);
        result.push(0);
        for (r, &g) in result.iter_mut().zip(&generator) {
            *r ^= multiply(g, factor);
        }
    }
    result
}

struct Grid {
    size: usize,
    dark: Vec<bool>,
    /// Modules with a fixed purpose, which carry no data and are not masked.
    fixed: Vec<bool>,
}

impl Grid {
    fn new(version: usize) -> Self {
        let size = 17 + 4 * version;
        let mut g = Self { size, dark: vec![false; size * size], fixed: vec![false; size * size] };
        for i in 0..size {
            g.fix(6, i, i % 2 == 0);
            g.fix(i, 6, i % 2 == 0);
        }
        for (cx, cy) in [(3, 3), (size as isize - 4, 3), (3, size as isize - 4)] {
            for dy in -4..=4isize {
                for dx in -4..=4isize {
                    let (x, y) = (cx + dx, cy + dy);
                    if (0..size as isize).contains(&x) && (0..size as isize).contains(&y) {
                        let ring = dx.abs().max(dy.abs());
                        g.fix(x as usize, y as usize, ring != 2 && ring != 4);
                    }
                }
            }
        }
        if version > 1 {
            let c = size - 7;
            for dy in 0..5 {
                for dx in 0..5 {
                    let ring = 2usize.abs_diff(dx).max(2usize.abs_diff(dy));
                    g.fix(c - 2 + dx, c - 2 + dy, ring != 1);
                }
            }
        }
        // Reserved here; the real values depend on the mask.
        g.format(0);
        g
    }

    fn fix(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y * self.size + x] = dark;
        self.fixed[y * self.size + x] = true;
    }

    /// Writes level M and the mask number, twice, next to the finders.
    fn format(&mut self, mask: u32) {
        let mut rest = mask;
        for _ in 0..10 {
            rest = (rest << 1) ^ ((rest >> 9) * 0x537);
        }
        let bits = (mask << 10 | rest) ^ 0x5412;
        let bit = |i: usize| bits >> i & 1 == 1;
        let n = self.size;
        for i in 0..6 {
            self.fix(8, i, bit(i));
        }
        self.fix(8, 7, bit(6));
        self.fix(8, 8, bit(7));
        self.fix(7, 8, bit(8));
        for i in 9..15 {
            self.fix(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.fix(n - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.fix(8, n - 15 + i, bit(i));
        }
        self.fix(8, n - 8, true);
    }

    /// Fills the free modules in the zigzag from the lower right corner.
    fn place(&mut self, codewords: &[u8]) {
        let mut bits = codewords.iter().flat_map(|&b| (0..8).rev().map(move |i| b >> i & 1 == 1));
        let mut right = self.size - 1;
        let mut up = true;
        loop {
            for step in 0..self.size {
                let y = if up { self.size - 1 - step } else { step };
                for x in [right, right - 1] {
                    let at = y * self.size + x;
                    if !self.fixed[at] {
                        self.dark[at] = bits.next().unwrap_or(false);
                    }
                }
            }
            up = !up;
            if right < 3 {
                return;
            }
            right -= if right == 8 { 3 } else { 2 }; // column 6 is the timing pattern
        }
    }

    fn masked(&self, mask: u32) -> QrCode {
        let mut g = Grid { size: self.size, dark: self.dark.clone(), fixed: self.fixed.clone() };
        for y in 0..self.size {
            for x in 0..self.size {
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                g.dark[y * self.size + x] ^= flip && !self.fixed[y * self.size + x];
            }
        }
        g.format(mask);
        QrCode { size: g.size, dark: g.dark }
    }
}

/// How hard the pattern is to read: long runs, blocks, things that look like
/// a finder, and an uneven share of dark modules.
fn penalty(code: &QrCode) -> usize {
    let n = code.size;
    let mut score = 0;
    for across in [true, false] {
        for a in 0..n {
            let line: Vec<bool> =
                (0..n).map(|b| if across { code.is_dark(b, a) } else { code.is_dark(a, b) }).collect();
            for run in line.chunk_by(|a, b| a == b) {
                if run.len() >= 5 {
                    score += run.len() - 2;
                }
            }
            const FINDER: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
            for w in line.windows(11) {
                if w == FINDER || w.iter().rev().eq(&FINDER) {
                    score += 40;
                }
            }
        }
    }
    for y in 1..n {
        for x in 1..n {
            let c = code.is_dark(x, y);
            if [(x - 1, y), (x, y - 1), (x - 1, y - 1)].iter().all(|&(x, y)| code.is_dark(x, y) == c) {
                score += 3;
            }
        }
    }
    let dark = code.dark.iter().filter(|&&d| d).count();
    score + (dark * 20).abs_diff(n * n * 10) / (n * n) * 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_bytes_match_the_standards_example() {
        // Version 1-M, "01234567" in the annex of ISO/IEC 18004.
        let data = [16, 32, 12, 86, 97, 128, 236, 17, 236, 17, 236, 17, 236, 17, 236, 17];
        assert_eq!(remainder(&data, 10), [165, 36, 212, 193, 237, 54, 199, 135, 44, 85]);
    }

    #[test]
    fn picks_the_smallest_size_and_refuses_what_does_not_fit() {
        assert_eq!(QrCode::encode("http://a.b").unwrap().size, 21);
        assert_eq!(QrCode::encode(&"a".repeat(62)).unwrap().size, 33);
        assert_eq!(QrCode::encode(&"a".repeat(106)).unwrap().size, 41);
        assert!(QrCode::encode(&"a".repeat(107)).is_none());
    }

    /// Prints codes as text for a real decoder: `cargo test qr -- --ignored --nocapture`.
    #[test]
    #[ignore = "for checking with another program"]
    fn print_for_a_decoder() {
        for len in [10, 25, 40, 60, 80, 100] {
            let text = format!("http://192.168.1.5:50123/{}", "0123456789abcdef".repeat(7));
            let code = QrCode::encode(&text[..len]).unwrap();
            println!("QR {}", &text[..len]);
            for y in 0..code.size {
                println!("{}", (0..code.size).map(|x| if code.is_dark(x, y) { '#' } else { '.' }).collect::<String>());
            }
        }
    }
}
