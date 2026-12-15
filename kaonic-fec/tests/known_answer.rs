//! Fixed frames that pin the wire format: header, length, CRC and parity layout. The CRC was
//! confirmed with zlib's CRC-32 and the level 1 and 4 parity with a separate long-division
//! encoder over GF(2^8) (0x11d).

/// Level and frame bytes for the payload `0, 1, …, 19`.
const VECTORS: [(usize, &str); 5] = [
    (
        0,
        "0000001400880c7769000102030405060708090a0b0c0d0e0f10111213",
    ),
    (
        1,
        "1010101400880c7769000102030405060708090a0b0c0d0e0f101112139eb5e44a05ee9878",
    ),
    (
        2,
        "2020201400880c7769000102030405060708090a0b0c0d0e0f10111213bb4939dc77fb83b753772e6d3ee45fc3",
    ),
    (
        3,
        "3030301400880c7769000102030405060708090a0b0c0d0e0f10111213ba18c29e346fc09b4d2d8402ce838b7ec0a341b334c09ff9c6496248bf84b506",
    ),
    (
        4,
        "4040401400880c7769000102030405060708090a0b0c0d0e0f10111213d92a037e",
    ),
];

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn encoding_matches_the_known_frames() {
    let payload: Vec<u8> = (0..20).collect();
    for (level, frame) in VECTORS {
        let mut out = [0u8; 128];
        let len = kaonic_fec::encode(level, &payload, &mut out).unwrap();
        assert_eq!(out[..len], hex(frame)[..], "level {level}");
    }
}

#[test]
fn known_frames_decode_to_the_payload() {
    let payload: Vec<u8> = (0..20).collect();
    for (level, frame) in VECTORS {
        let mut frame = hex(frame);
        let decoded = kaonic_fec::decode(&mut frame).unwrap();
        assert_eq!((decoded.level, decoded.corrected), (level, 0));
        assert_eq!(frame[decoded.payload], payload[..]);
    }
}
