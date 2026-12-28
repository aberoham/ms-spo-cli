//! quickXorHash, the hash Graph gives for files in SharePoint and OneDrive
//! (Docs: the algorithm is published with the OneDrive API reference). It is
//! a checksum, not a cryptographic hash.

const WIDTH_BITS: usize = 160;
const WIDTH_BYTES: usize = WIDTH_BITS / 8;
const SHIFT: usize = 11;

/// Byte `i` of the input is XORed into a 160-bit block at bit `11 × i`,
/// wrapping round; the length is then XORed into the last eight bytes.
#[derive(Debug, Clone)]
pub struct QuickXor {
    block: [u8; WIDTH_BYTES],
    position: usize,
    length: u64,
}

impl Default for QuickXor {
    fn default() -> Self {
        Self {
            block: [0; WIDTH_BYTES],
            position: 0,
            length: 0,
        }
    }
}

impl QuickXor {
    pub fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            let index = self.position / 8;
            let spread = u16::from(*byte) << (self.position % 8);
            self.block[index] ^= (spread & 0xff) as u8;
            self.block[(index + 1) % WIDTH_BYTES] ^= (spread >> 8) as u8;
            self.position = (self.position + SHIFT) % WIDTH_BITS;
        }
        self.length += bytes.len() as u64;
    }

    pub fn length(&self) -> u64 {
        self.length
    }

    /// The hash as Graph writes it, in base64.
    pub fn finish(mut self) -> String {
        use base64::Engine;
        for (offset, byte) in self.length.to_le_bytes().into_iter().enumerate() {
            self.block[WIDTH_BYTES - 8 + offset] ^= byte;
        }
        base64::engine::general_purpose::STANDARD.encode(self.block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Microsoft's published C# sample, transcribed: 64-bit cells, the last
    /// of 32 bits, filled column by column. The code above is written from
    /// the description instead, so the two check each other.
    fn published(data: &[u8]) -> Vec<u8> {
        let mut cells = [0_u64; 3];
        let (mut index, mut offset) = (0_usize, 0_usize);
        for start in 0..data.len().min(160) {
            let last = index == 2;
            let bits = if last { 32 } else { 64 };
            if offset <= bits - 8 {
                for byte in data.iter().skip(start).step_by(160) {
                    cells[index] ^= u64::from(*byte) << offset;
                }
            } else {
                let next = if last { 0 } else { index + 1 };
                let low = bits - offset;
                let mixed = data
                    .iter()
                    .skip(start)
                    .step_by(160)
                    .fold(0_u8, |mixed, byte| mixed ^ byte);
                cells[index] ^= u64::from(mixed) << offset;
                cells[next] ^= u64::from(mixed) >> low;
            }
            offset += 11;
            while offset >= bits {
                index = if last { 0 } else { index + 1 };
                offset -= bits;
            }
        }
        let mut out = Vec::new();
        out.extend(cells[0].to_le_bytes());
        out.extend(cells[1].to_le_bytes());
        out.extend(&cells[2].to_le_bytes()[..4]);
        for (at, byte) in (data.len() as u64).to_le_bytes().into_iter().enumerate() {
            out[12 + at] ^= byte;
        }
        out
    }

    fn hash(data: &[u8]) -> Vec<u8> {
        use base64::Engine;
        let mut hash = QuickXor::default();
        // In uneven pieces, as chunks arrive.
        for piece in data.chunks(7) {
            hash.update(piece);
        }
        base64::engine::general_purpose::STANDARD
            .decode(hash.finish())
            .unwrap()
    }

    #[test]
    fn it_agrees_with_the_published_sample_at_every_length() {
        let data: Vec<u8> = (0..2_000_u32).map(|n| (n * 31 % 251) as u8).collect();
        for length in (0..400).chain([1_000, 1_999, 2_000]) {
            assert_eq!(
                hash(&data[..length]),
                published(&data[..length]),
                "{length}"
            );
        }
    }

    #[test]
    fn the_empty_file_hashes_to_zero() {
        assert_eq!(QuickXor::default().finish(), "AAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    }
}
