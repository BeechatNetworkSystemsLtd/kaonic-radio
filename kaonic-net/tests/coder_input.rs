//! Coders refuse short, cut and inconsistent frames instead of panicking or returning stale bytes.

use kaonic_frame::frame::Frame;
use kaonic_net::coder::{BinaryPacketCoder, FecPacketCoder, LdpcPacketCoder, PacketCoder};
use kaonic_net::packet::{Packet, HEADER_SIZE};

const SIZE: usize = 2048;

fn packet_of(data: &[u8]) -> Packet<SIZE> {
    let mut packet: Packet<SIZE> = Packet::new();

    packet.frame_mut().push_data(data).expect("fits");
    packet.build();
    packet
}

fn frame_of(bytes: &[u8]) -> Frame<SIZE> {
    let mut frame = Frame::new();

    frame.copy_from_slice(bytes);
    frame
}

fn encoded<C: PacketCoder<SIZE>>(coder: &mut C, packet: &Packet<SIZE>) -> Vec<u8> {
    let mut frame = Frame::new();

    coder.encode(packet, &mut frame).expect("encoded");
    frame.as_slice().to_vec()
}

/// Every prefix and a padded copy of a valid frame decodes or is refused, without a panic, and
/// anything accepted is the original payload.
fn cut_frames_never_panic<C: PacketCoder<SIZE>>(coder: &mut C) {
    let data: Vec<u8> = (0..700u32).map(|i| (i * 13 + 5) as u8).collect();
    let packet = packet_of(&data);
    let frame = encoded(coder, &packet);
    let mut received = Packet::new();

    for len in 0..=frame.len() + 40 {
        let mut bytes = frame.clone();

        bytes.resize(len, 0x5a);

        if coder.decode(&frame_of(&bytes), &mut received).is_ok() {
            assert_eq!(received.frame().as_slice(), &data[..], "accepted a wrong payload at length {len}");
        }
    }
}

#[test]
fn binary_frames_of_any_length_are_safe() {
    cut_frames_never_panic(&mut BinaryPacketCoder::<SIZE>::new());
}

#[test]
fn ldpc_frames_of_any_length_are_safe() {
    cut_frames_never_panic(&mut LdpcPacketCoder::<SIZE>::new());
}

#[test]
fn fec_frames_of_any_length_are_safe() {
    cut_frames_never_panic(&mut FecPacketCoder::<SIZE, 1>::new());
}

#[test]
fn a_header_claiming_more_than_the_frame_holds_is_refused() {
    let mut coder = BinaryPacketCoder::<SIZE>::new();
    let mut frame = encoded(&mut coder, &packet_of(b"short"));

    frame[10..12].copy_from_slice(&1500u16.to_le_bytes());
    assert!(coder.decode(&frame_of(&frame), &mut Packet::new()).is_err());

    // An FEC frame is valid as a whole, so the lie has to be inside the packet it carries.
    let mut fec = FecPacketCoder::<SIZE, 1>::new();
    let mut joined = packet_of(b"short").header().pack().to_vec();

    joined[10..12].copy_from_slice(&1500u16.to_le_bytes());
    joined.extend_from_slice(b"short");

    let mut out = [0u8; 2047];
    let len = kaonic_fec::encode(1, &joined, &mut out).expect("fits");

    assert!(fec.decode(&frame_of(&out[..len]), &mut Packet::new()).is_err());
    assert_eq!(fec.stats().failed, 1);

    // Too short to hold a packet header at all.
    let len = kaonic_fec::encode(1, &joined[..HEADER_SIZE - 1], &mut out).expect("fits");

    assert!(fec.decode(&frame_of(&out[..len]), &mut Packet::new()).is_err());
    assert_eq!(fec.stats().failed, 2);
}

/// Pins the FEC frame layout: a fixed packet must always give the same bytes on the air.
#[test]
fn fec_frames_keep_their_wire_format() {
    let mut packet = packet_of(b"kaonic fec frame");

    packet.header_mut().set_id(0x1234_5678).set_seq(0).set_seq_count(1);

    let level1 = encoded(&mut FecPacketCoder::<SIZE, 1>::new(), &packet);
    let level4 = encoded(&mut FecPacketCoder::<SIZE, 4>::new(), &packet);

    assert_eq!((level1.len(), kaonic_crc::crc32(&level1)), (49, GOLDEN_L1));
    assert_eq!((level4.len(), kaonic_crc::crc32(&level4)), (45, GOLDEN_L4));
}

const GOLDEN_L1: u32 = 0x69DD_CA7C;
const GOLDEN_L4: u32 = 0x80BB_B4D3;
