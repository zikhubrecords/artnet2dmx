//! Packet encoding shared by the USB bridge and the Raspberry Pi transmitter.

pub const OUTPUT_COUNT: usize = 4;
pub const PACKET_SIZE: usize = 32;
pub const PACKETS: usize = 20;
pub const DATA: usize = 18;
const SYMBOL: usize = 29;

pub type Burst = [[u8; PACKET_SIZE]; PACKETS];

pub struct Encoder([[u8; DATA]; 2]);

impl Default for Encoder {
    fn default() -> Self {
        // Lagrange interpolation gives columns 18 and 19 of V(18,18)^-1 V(18,20).
        let coefficients = std::array::from_fn(|r| {
            let y = pow(2, (DATA + r) as u16);
            std::array::from_fn(|i| {
                let x = pow(2, i as u16);
                let (mut numerator, mut denominator) = (1, 1);
                for j in 0..DATA {
                    if i != j {
                        let xj = pow(2, j as u16);
                        numerator = mul(numerator, y ^ xj);
                        denominator = mul(denominator, x ^ xj);
                    }
                }
                mul(numerator, pow(denominator, 254))
            })
        });
        Self(coefficients)
    }
}

impl Encoder {
    pub fn encode(&self, output: u8, sequence: u8, slots: &[u8; 512]) -> Burst {
        let mut out = [[0; PACKET_SIZE]; PACKETS];
        for (i, packet) in out.iter_mut().enumerate() {
            packet[..3].copy_from_slice(&[output, sequence, i as u8]);
        }
        for (i, &v) in slots.iter().enumerate() {
            out[i / SYMBOL][3 + i % SYMBOL] = v;
        }
        for r in 0..2 {
            for i in 0..DATA {
                for j in 0..SYMBOL {
                    out[DATA + r][3 + j] ^= mul(self.0[r][i], out[i][3 + j]);
                }
            }
        }
        out
    }
}

// RFC 5510 section 8: GF(256), polynomial x^8+x^4+x^3+x^2+1.
fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut result = 0;
    for _ in 0..8 {
        if b & 1 != 0 {
            result ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    result
}

fn pow(mut a: u8, mut n: u16) -> u8 {
    let mut r = 1;
    while n != 0 {
        if n & 1 != 0 {
            r = mul(r, a);
        }
        a = mul(a, a);
        n >>= 1;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_repair_vector_and_padding() {
        let mut slots = [0; 512];
        slots[0] = 1;
        slots[29] = 0x80;
        let p = Encoder::default().encode(2, 42, &slots);
        assert_eq!(&p[0][..3], &[2, 42, 0]);
        assert_eq!(p[18][3], 0x1a);
        assert_eq!(p[19][3], 0x58);
        assert!(p[17][22..].iter().all(|&b| b == 0));
    }

    #[test]
    fn recovers_every_two_packet_erasure() {
        let encoder = Encoder::default();
        let c = encoder.0;
        let mut slots = [0; 512];
        for (i, b) in slots.iter_mut().enumerate() {
            *b = (i * 73 + 19) as u8;
        }
        let packets = encoder.encode(0, 7, &slots);
        for a in 0..PACKETS {
            for b in a + 1..PACKETS {
                let missing: Vec<_> = (0..DATA).filter(|&i| i == a || i == b).collect();
                if missing.is_empty() {
                    continue;
                }
                let rows: Vec<_> = (0..2).filter(|r| DATA + r != a && DATA + r != b).collect();
                assert!(rows.len() >= missing.len());
                for col in 0..SYMBOL {
                    let mut rhs = [0u8; 2];
                    for (n, &r) in rows.iter().take(missing.len()).enumerate() {
                        rhs[n] = packets[DATA + r][3 + col];
                        for (i, packet) in packets.iter().enumerate().take(DATA) {
                            if !missing.contains(&i) {
                                rhs[n] ^= mul(c[r][i], packet[3 + col]);
                            }
                        }
                    }
                    if missing.len() == 1 {
                        let recovered = mul(rhs[0], pow(c[rows[0]][missing[0]], 254));
                        assert_eq!(recovered, packets[missing[0]][3 + col]);
                    } else {
                        let (x, y) = (missing[0], missing[1]);
                        let (aa, bb) = (c[rows[0]][x], c[rows[0]][y]);
                        let (cc, dd) = (c[rows[1]][x], c[rows[1]][y]);
                        let inverse = pow(mul(aa, dd) ^ mul(bb, cc), 254);
                        let rx = mul(mul(rhs[0], dd) ^ mul(rhs[1], bb), inverse);
                        let ry = mul(mul(aa, rhs[1]) ^ mul(cc, rhs[0]), inverse);
                        assert_eq!(rx, packets[x][3 + col], "lost {a}, {b}");
                        assert_eq!(ry, packets[y][3 + col], "lost {a}, {b}");
                    }
                }
            }
        }
    }
}
