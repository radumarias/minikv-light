//! CRC-64 (the polynomial of XZ), eight bytes at a time.

const POLY: u64 = 0xC96C_5795_D787_0F42;
static TABLES: [[u64; 256]; 8] = tables();

/// The value a new sum starts with.
pub const START: u64 = !0;

const fn tables() -> [[u64; 256]; 8] {
    let mut t = [[0u64; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u64;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 { (c >> 1) ^ POLY } else { c >> 1 };
            bit += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 8 {
        let mut i = 0;
        while i < 256 {
            t[n][i] = (t[n - 1][i] >> 8) ^ t[0][(t[n - 1][i] & 0xff) as usize];
            i += 1;
        }
        n += 1;
    }
    t
}

/// Goes on with a sum over more bytes.
pub fn update(mut crc: u64, bytes: &[u8]) -> u64 {
    let (words, rest) = bytes.as_chunks::<8>();
    for word in words {
        let x = crc ^ u64::from_le_bytes(*word);
        crc = 0;
        for (i, table) in TABLES.iter().rev().enumerate() {
            crc ^= table[(x >> (8 * i)) as usize & 0xff];
        }
    }
    for &b in rest {
        crc = (crc >> 8) ^ TABLES[0][(crc as u8 ^ b) as usize];
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_value() {
        assert_eq!(!update(START, b"123456789"), 0x995D_C9BB_DF19_39FA);
    }

    #[test]
    fn in_pieces_is_the_same() {
        let bytes: Vec<u8> = (0..100).map(|i| (i * 7) as u8).collect();
        for cut in 0..=bytes.len() {
            let (a, b) = bytes.split_at(cut);
            assert_eq!(update(update(START, a), b), update(START, &bytes));
        }
    }
}
