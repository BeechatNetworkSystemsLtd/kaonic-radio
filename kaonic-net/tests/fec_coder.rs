//! FecPacketCoder: round trips at every level, payload limits, correction and refusal.

use kaonic_frame::frame::Frame;
use kaonic_net::coder::{FecPacketCoder, PacketCoder};
use kaonic_net::packet::{Packet, HEADER_SIZE};

const SIZE: usize = 2048;

fn packet_of(len: usize) -> Packet<SIZE> {
    let mut packet: Packet<SIZE> = Packet::new();
    let data: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
    packet.frame_mut().push_data(&data).expect("packet with data");
    packet.build();
    packet
}

fn round_trip<const LEVEL: usize>() {
    let mut coder = FecPacketCoder::<SIZE, LEVEL>::new();
    let max = <FecPacketCoder<SIZE, LEVEL> as PacketCoder<SIZE>>::MAX_PAYLOAD_SIZE;
    for len in [1, 100, 867, max] {
        let packet = packet_of(len);
        let mut frame: Frame<SIZE> = Frame::new();
        coder.encode(&packet, &mut frame).expect("encoded frame");
        assert!(frame.len() <= 2047, "level {LEVEL}: frame of {} bytes", frame.len());
        let mut received: Packet<SIZE> = Packet::new();
        coder.decode(&frame, &mut received).expect("decoded frame");
        assert!(received.validate());
        assert_eq!(received.frame().as_slice(), packet.frame().as_slice());
    }
}

#[test]
fn every_level_round_trips_up_to_its_maximum() {
    round_trip::<0>();
    round_trip::<1>();
    round_trip::<2>();
    round_trip::<3>();
    round_trip::<4>();
}

#[test]
fn payload_limits_fill_one_radio_frame() {
    assert_eq!(<FecPacketCoder<SIZE, 0> as PacketCoder<SIZE>>::MAX_PAYLOAD_SIZE, 2038 - HEADER_SIZE);
    assert!(<FecPacketCoder<SIZE, 1> as PacketCoder<SIZE>>::MAX_PAYLOAD_SIZE >= 1950);
    assert!(<FecPacketCoder<SIZE, 2> as PacketCoder<SIZE>>::MAX_PAYLOAD_SIZE >= 1890);
}

#[test]
fn a_burst_is_corrected_and_too_much_damage_is_refused() {
    let mut coder = FecPacketCoder::<SIZE, 1>::new();
    let packet = packet_of(1500);
    let mut frame: Frame<SIZE> = Frame::new();
    coder.encode(&packet, &mut frame).expect("encoded frame");

    // Level 1 corrects 4 bytes per block; bytes are striped across the blocks, so a burst of
    // 4 × blocks bytes is within reach.
    let blocks = (frame.as_slice()[0] & 7) as usize + 1;
    let span = 4 * blocks;
    let mut burst = frame;
    for byte in &mut burst.as_slice_mut()[200..200 + span] {
        *byte ^= 0x5a;
    }
    let mut received: Packet<SIZE> = Packet::new();
    coder.decode(&burst, &mut received).expect("corrected frame");
    assert_eq!(received.frame().as_slice(), packet.frame().as_slice());

    let mut ruined = frame;
    for byte in ruined.as_slice_mut()[3..].iter_mut().step_by(3) {
        *byte ^= 0x33;
    }
    assert!(coder.decode(&ruined, &mut received).is_err());

    let stats = coder.stats();
    assert_eq!((stats.frames, stats.corrected_frames, stats.failed), (2, 1, 1));
    assert_eq!(stats.corrected_bytes, span as u64);
}
