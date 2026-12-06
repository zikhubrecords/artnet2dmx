//! Art-Net packet parsing and ArtPollReply encoding.
//!
//! Only the packet types this bridge needs are decoded; every other opcode is
//! reported as [`Packet::Ignored`] so the caller can count it without
//! treating it as an error.

use std::net::Ipv4Addr;
use std::ops::RangeInclusive;

pub const ARTNET_ID: &[u8; 8] = b"Art-Net\0";
pub const ARTNET_PORT: u16 = 6454;

pub const OP_POLL: u16 = 0x2000;
pub const OP_POLL_REPLY: u16 = 0x2100;
pub const OP_DMX: u16 = 0x5000;

/// Nodes must ignore packets older than protocol revision 14.
pub const PROTOCOL_VERSION: u16 = 14;

/// Largest packet we can receive: 18 byte ArtDmx header plus 512 slots.
pub const MAX_PACKET_LEN: usize = 530;

pub const POLL_REPLY_LEN: usize = 239;

const HEADER_LEN: usize = 12;
const ARTPOLL_MIN_LEN: usize = 14;
const ARTDMX_HEADER_LEN: usize = 18;

#[derive(Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    Poll {
        target: Option<RangeInclusive<u16>>,
    },
    Dmx {
        /// 15 bit net:sub-net:universe value.
        port_address: u16,
        sequence: u8,
        /// Slot data, 1..=512 bytes, start code excluded.
        data: &'a [u8],
    },
    /// A well-formed Art-Net packet this bridge does not act on.
    Ignored,
}

/// Parses one datagram.
///
/// Returns `None` when the buffer is not a usable Art-Net packet. The caller
/// counts those as malformed; nothing here can panic on hostile input.
pub fn parse(buf: &[u8]) -> Option<Packet<'_>> {
    if buf.len() < HEADER_LEN || &buf[0..8] != ARTNET_ID {
        return None;
    }

    // The opcode is little endian; everything else in Art-Net is big endian.
    let opcode = u16::from_le_bytes([buf[8], buf[9]]);
    let protocol = u16::from_be_bytes([buf[10], buf[11]]);

    match opcode {
        OP_POLL => {
            if buf.len() < ARTPOLL_MIN_LEN || protocol < PROTOCOL_VERSION {
                return None;
            }
            let target = (buf[12] & 0x20 != 0).then(|| {
                // Legacy short polls omit these fields; omitted bytes are zero.
                let byte = |index| buf.get(index).copied().unwrap_or_default();
                let top = u16::from_be_bytes([byte(14), byte(15)]) & 0x7fff;
                let bottom = u16::from_be_bytes([byte(16), byte(17)]) & 0x7fff;
                bottom..=top
            });
            Some(Packet::Poll { target })
        }
        OP_DMX => {
            if buf.len() < ARTDMX_HEADER_LEN || protocol < PROTOCOL_VERSION {
                return None;
            }
            let sequence = buf[12];
            let sub_uni = buf[14];
            let net = buf[15];
            let length = u16::from_be_bytes([buf[16], buf[17]]) as usize;

            if length == 0 || length > 512 || buf.len() < ARTDMX_HEADER_LEN + length {
                return None;
            }

            // Net is 7 bit; the top bit is reserved and must be masked off.
            let port_address = (((net & 0x7F) as u16) << 8) | sub_uni as u16;

            Some(Packet::Dmx {
                port_address,
                sequence,
                data: &buf[ARTDMX_HEADER_LEN..ARTDMX_HEADER_LEN + length],
            })
        }
        _ => Some(Packet::Ignored),
    }
}

/// Returns true when `sequence` arrived out of order relative to `previous`.
///
/// Sequence 0 means the sender has disabled sequencing, so it never counts.
pub fn is_out_of_order(previous: u8, sequence: u8) -> bool {
    if previous == 0 || sequence == 0 {
        return false;
    }
    // Half the 8 bit space is treated as "behind", the rest as a normal advance.
    sequence.wrapping_sub(previous) > 127
}

/// Everything the ArtPollReply needs to describe this node.
pub struct NodeIdentity<'a> {
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
    pub short_name: &'a str,
    pub long_name: &'a str,
    pub node_report: &'a str,
    /// Port-address of each configured output.
    pub port_addresses: [Option<u16>; 4],
    /// Whether the local transmitter recently sent data for each output.
    pub transmitting: [bool; 4],
}

/// Encodes an ArtPollReply into a caller-owned buffer.
///
/// Offsets follow the Art-Net 4 specification, table "ArtPollReply".
pub fn build_poll_reply(out: &mut [u8; POLL_REPLY_LEN], id: &NodeIdentity<'_>) {
    out.fill(0);

    out[0..8].copy_from_slice(ARTNET_ID);
    out[8..10].copy_from_slice(&OP_POLL_REPLY.to_le_bytes());
    out[10..14].copy_from_slice(&id.ip.octets());
    out[14..16].copy_from_slice(&ARTNET_PORT.to_le_bytes());

    out[16] = 0; // VersInfoH
    out[17] = 1; // VersInfoL

    // NetSwitch and SubSwitch are node-wide in Art-Net, so they can only
    // advertise one net:sub-net. The first active output wins; outputs on a
    // different net are still served, they are just described imprecisely here.
    let first = id
        .port_addresses
        .iter()
        .flatten()
        .copied()
        .next()
        .unwrap_or(0);
    out[18] = ((first >> 8) & 0x7F) as u8; // NetSwitch
    out[19] = ((first >> 4) & 0x0F) as u8; // SubSwitch

    out[20] = 0x00; // OemHi
    out[21] = 0xFF; // Oem: unregistered
    out[22] = 0; // UbeaVersion

    out[23] = 0xC0; // Status1: normal indicators, fixed port mapping.

    out[24] = 0x00; // EstaManLo
    out[25] = 0x00; // EstaManHi

    write_str(&mut out[26..44], id.short_name); // PortName[18]
    write_str(&mut out[44..108], id.long_name); // LongName[64]
    write_str(&mut out[108..172], id.node_report); // NodeReport[64]

    let num_ports = id.port_addresses.iter().filter(|p| p.is_some()).count() as u8;
    out[172] = 0; // NumPortsHi
    out[173] = num_ports; // NumPortsLo

    for (i, addr) in id.port_addresses.iter().enumerate() {
        if let Some(addr) = addr {
            out[174 + i] = 0x80; // PortTypes: output, DMX512
            out[182 + i] = if id.transmitting[i] { 0x80 } else { 0 }; // GoodOutputA
            out[190 + i] = (addr & 0x0F) as u8; // SwOut
            out[213 + i] = 0xC0; // GoodOutputB: RDM disabled, continuous output.
        }
    }
    // GoodInput[178..182] and SwIn[186..190] stay zero: this node has no inputs.

    out[200] = 0x00; // Style: StNode
    out[201..207].copy_from_slice(&id.mac);
    out[207..211].copy_from_slice(&id.ip.octets()); // BindIp
    out[211] = 1; // BindIndex: first (and only) device
    out[212] = 0x08; // Status2: supports 15 bit port-addresses
}

/// Copies `s` into `dst` as a null-terminated string, truncating if needed.
fn write_str(dst: &mut [u8], s: &str) {
    let max = dst.len() - 1;
    let n = s.len().min(max);
    dst[..n].copy_from_slice(&s.as_bytes()[..n]);
    dst[n..].fill(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an ArtDmx packet with an explicit declared length.
    fn artdmx(net: u8, sub_uni: u8, sequence: u8, slots: &[u8], declared_len: u16) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(ARTNET_ID);
        p.extend_from_slice(&OP_DMX.to_le_bytes());
        p.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        p.push(sequence);
        p.push(0); // Physical
        p.push(sub_uni);
        p.push(net);
        p.extend_from_slice(&declared_len.to_be_bytes());
        p.extend_from_slice(slots);
        p
    }

    fn artpoll() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(ARTNET_ID);
        p.extend_from_slice(&OP_POLL.to_le_bytes());
        p.extend_from_slice(&PROTOCOL_VERSION.to_be_bytes());
        p.push(0); // Flags
        p.push(0); // DiagPriority
        p
    }

    #[test]
    fn artdmx_slots_reach_the_output_unchanged() {
        let packet = artdmx(0, 0, 1, &[10, 20, 30, 40], 4);
        match parse(&packet) {
            Some(Packet::Dmx { data, sequence, .. }) => {
                assert_eq!(data, &[10, 20, 30, 40]);
                assert_eq!(sequence, 1);
            }
            other => panic!("expected ArtDmx, got {:?}", other),
        }
    }

    /// Controllers address a universe as net:sub-net:universe. Getting this
    /// composition wrong silently routes a show onto the wrong DMX port.
    #[test]
    fn port_address_combines_net_subnet_and_universe() {
        let cases = [
            (0u8, 0x00u8, 0u16),
            (0, 0x01, 1),
            (0, 0x1F, 31),
            (1, 0x00, 256),
            (0x7F, 0xFF, 32767),
        ];
        for (net, sub_uni, expected) in cases {
            match parse(&artdmx(net, sub_uni, 1, &[1], 1)) {
                Some(Packet::Dmx { port_address, .. }) => assert_eq!(
                    port_address, expected,
                    "net={:#x} sub_uni={:#x}",
                    net, sub_uni
                ),
                other => panic!("expected ArtDmx, got {:?}", other),
            }
        }
    }

    /// The top bit of Net is reserved; treating it as data would alias two
    /// different universes onto the same output.
    #[test]
    fn reserved_net_bit_is_masked_off() {
        let with_bit = artdmx(0x80, 0x05, 1, &[1], 1);
        let without = artdmx(0x00, 0x05, 1, &[1], 1);
        assert_eq!(parse(&with_bit), parse(&without));
    }

    /// Hostile or truncated input arrives on an open UDP port; none of it may
    /// take the bridge down or be mistaken for slot data.
    #[test]
    fn malformed_input_is_rejected_without_panicking() {
        let mut truncated = artdmx(0, 0, 1, &[1, 2, 3], 3);
        truncated.truncate(20); // declares 3 slots, carries 2

        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty", vec![]),
            ("header only", ARTNET_ID.to_vec()),
            (
                "wrong id",
                b"NotArt-\0\x00\x50\x00\x0e\x00\x00\x00\x00\x00\x01".to_vec(),
            ),
            ("declared length 0", artdmx(0, 0, 1, &[], 0)),
            ("declared length over 512", artdmx(0, 0, 1, &[1], 513)),
            ("payload shorter than declared", truncated),
        ];
        for (name, packet) in cases {
            assert_eq!(parse(&packet), None, "{} should be rejected", name);
        }
    }

    /// Art-Net requires nodes to drop packets from pre-revision-14 senders.
    #[test]
    fn older_protocol_revisions_are_rejected() {
        let mut packet = artdmx(0, 0, 1, &[1], 1);
        packet[10..12].copy_from_slice(&13u16.to_be_bytes());
        assert_eq!(parse(&packet), None);
    }

    #[test]
    fn artpoll_is_recognised() {
        assert_eq!(parse(&artpoll()), Some(Packet::Poll { target: None }));
    }

    #[test]
    fn targeted_artpoll_reads_the_inclusive_range_and_zero_fills_missing_fields() {
        let mut packet = artpoll();
        packet[12] = 0x20;
        assert_eq!(
            parse(&packet),
            Some(Packet::Poll {
                target: Some(0..=0)
            })
        );
        packet.extend_from_slice(&[0x01, 0x02, 0x00, 0xfe]);
        assert_eq!(
            parse(&packet),
            Some(Packet::Poll {
                target: Some(0xfe..=0x102)
            })
        );
    }

    /// Unknown opcodes are normal traffic on an Art-Net network (ArtSync,
    /// ArtTodRequest...). They must be ignored, not counted as malformed.
    #[test]
    fn unknown_opcodes_are_ignored_not_rejected() {
        let mut packet = artpoll();
        packet[8..10].copy_from_slice(&0x5200u16.to_le_bytes()); // ArtSync
        assert_eq!(parse(&packet), Some(Packet::Ignored));
    }

    /// Sequence is diagnostic only: it must never be read as a gap when the
    /// sender has disabled it (0) or when packets simply advance.
    #[test]
    fn out_of_order_detection_ignores_disabled_and_normal_sequences() {
        assert!(
            !is_out_of_order(0, 5),
            "sequencing disabled by receiver side"
        );
        assert!(!is_out_of_order(5, 0), "sequencing disabled by sender");
        assert!(!is_out_of_order(5, 6), "normal advance");
        assert!(!is_out_of_order(250, 3), "wraparound is still forward");
        assert!(is_out_of_order(5, 4), "gone backwards");
        assert!(is_out_of_order(200, 100), "gone backwards across a gap");
    }

    fn identity() -> NodeIdentity<'static> {
        NodeIdentity {
            ip: Ipv4Addr::new(192, 168, 1, 50),
            mac: [1, 2, 3, 4, 5, 6],
            short_name: "artnet2dmx",
            long_name: "artnet2dmx 0.1.0",
            node_report: "#0001 [0000] ready",
            port_addresses: [Some(0), Some(0x105), None, None],
            transmitting: [true, false, false, false],
        }
    }

    /// Controllers discover this node by parsing fixed offsets in the reply.
    /// A field at the wrong offset makes the bridge invisible or misaddressed.
    #[test]
    fn poll_reply_advertises_the_node_at_the_specified_offsets() {
        let mut reply = [0u8; POLL_REPLY_LEN];
        build_poll_reply(&mut reply, &identity());

        assert_eq!(&reply[0..8], ARTNET_ID);
        assert_eq!(u16::from_le_bytes([reply[8], reply[9]]), OP_POLL_REPLY);
        assert_eq!(&reply[10..14], &[192, 168, 1, 50]);
        assert_eq!(u16::from_le_bytes([reply[14], reply[15]]), ARTNET_PORT);
        assert_eq!(&reply[26..36], b"artnet2dmx");
        assert_eq!(reply[173], 2, "two outputs are configured");
        assert_eq!(&reply[201..207], &[1, 2, 3, 4, 5, 6], "MAC");
        assert_eq!(&reply[207..211], &[192, 168, 1, 50], "BindIp");
    }

    /// Only mapped channels may advertise as outputs: a controller that sees a
    /// port type on an unmapped channel will send data nothing consumes.
    #[test]
    fn poll_reply_describes_only_mapped_outputs() {
        let mut reply = [0u8; POLL_REPLY_LEN];
        build_poll_reply(&mut reply, &identity());

        assert_eq!(&reply[174..178], &[0x80, 0x80, 0x00, 0x00], "PortTypes");
        assert_eq!(&reply[182..186], &[0x80, 0, 0, 0], "GoodOutputA");
        assert_eq!(&reply[213..217], &[0xc0, 0xc0, 0, 0], "GoodOutputB");
        assert_eq!(&reply[178..182], &[0, 0, 0, 0], "GoodInput: no inputs");
        // SwOut carries the low nibble of each port-address.
        assert_eq!(&reply[190..194], &[0x00, 0x05, 0x00, 0x00], "SwOut");
        // NetSwitch/SubSwitch are node-wide and describe the first active
        // output, which is universe 0 on port A.
        assert_eq!(reply[18], 0x00, "NetSwitch");
        assert_eq!(reply[19], 0x00, "SubSwitch");
    }

    /// Names are fixed-width and null-terminated; an over-long one must be
    /// truncated rather than overflow into the next field.
    #[test]
    fn over_long_names_are_truncated_and_terminated() {
        let long = "x".repeat(100);
        let mut id = identity();
        id.short_name = &long;
        let mut reply = [0u8; POLL_REPLY_LEN];
        build_poll_reply(&mut reply, &id);

        assert_eq!(
            &reply[26..43],
            &[b'x'; 17],
            "17 characters fit in PortName[18]"
        );
        assert_eq!(reply[43], 0, "null terminator inside PortName");
        assert_eq!(
            &reply[44..60],
            b"artnet2dmx 0.1.0",
            "the overflow did not spill into LongName"
        );
    }
}
