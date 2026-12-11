//! Deterministic fixture generator and conformance tests for `apple/Fixtures/wire.binpb`
//! and `apple/Fixtures/av1.binpb` (plus streaming framer & round-trip tests).
//!
//! Run `SKIFF_WRITE_FIXTURES=1 cargo test -j 4 write_fixtures` (and `write_keys_fixture` in
//! `src/keys.rs`) to regenerate `wire.binpb` and `keys.binpb` deterministically.

#[path = "fixtures_refused.rs"]
mod refused;
#[path = "fixtures_valid.rs"]
mod valid;

use super::*;
use crate::proto::skiff::fixtures as fpb;
use crate::proto::skiff::fixtures::__buffa::oneof::wire_case;
use buffa::{DecodeOptions, Message as _};
use std::collections::HashSet;
use std::path::PathBuf;

pub(super) fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("apple/Fixtures")
        .join(name)
}

pub(super) fn append_tag(field: u32, wire_type: u8, out: &mut Vec<u8>) {
    encode_varint((u64::from(field) << 3) | u64::from(wire_type), out);
}

pub(super) fn append_varint_field(field: u32, value: u64, out: &mut Vec<u8>) {
    append_tag(field, 0, out);
    encode_varint(value, out);
}

pub(super) fn append_bytes_field(field: u32, data: &[u8], out: &mut Vec<u8>) {
    append_tag(field, 2, out);
    encode_varint(data.len() as u64, out);
    out.extend_from_slice(data);
}

pub(super) fn valid_msg_case(
    name: &str,
    kind: fpb::MessageKind,
    payload: Vec<u8>,
    canonical: Vec<u8>,
) -> fpb::WireCase {
    fpb::WireCase {
        name: Some(name.to_owned()),
        input: Some(wire_case::Input::from(fpb::WireMessage {
            kind: Some(kind),
            payload: Some(payload),
            ..Default::default()
        })),
        verdict: Some(wire_case::Verdict::Canonical(canonical)),
        ..Default::default()
    }
}

pub(super) fn valid_roundtrip<M: WireMessage>(
    name: &str,
    kind: fpb::MessageKind,
    msg: &M,
) -> fpb::WireCase {
    let bytes = msg.encode();
    valid_msg_case(name, kind, bytes.clone(), bytes)
}

pub(super) fn refused_msg_case(
    name: &str,
    kind: fpb::MessageKind,
    payload: Vec<u8>,
    rule: fpb::RefusalRule,
) -> fpb::WireCase {
    fpb::WireCase {
        name: Some(name.to_owned()),
        input: Some(wire_case::Input::from(fpb::WireMessage {
            kind: Some(kind),
            payload: Some(payload),
            ..Default::default()
        })),
        verdict: Some(wire_case::Verdict::Refused(rule)),
        ..Default::default()
    }
}

pub(super) fn valid_framed_case(name: &str, payload: Vec<u8>) -> fpb::WireCase {
    let framed = frame_bytes(&payload).expect("valid framed vector fits MAX_MESSAGE");
    fpb::WireCase {
        name: Some(name.to_owned()),
        input: Some(wire_case::Input::Framed(framed)),
        verdict: Some(wire_case::Verdict::Canonical(payload)),
        ..Default::default()
    }
}

pub(super) fn refused_framed_case(
    name: &str,
    framed: Vec<u8>,
    rule: fpb::RefusalRule,
) -> fpb::WireCase {
    fpb::WireCase {
        name: Some(name.to_owned()),
        input: Some(wire_case::Input::Framed(framed)),
        verdict: Some(wire_case::Verdict::Refused(rule)),
        ..Default::default()
    }
}

fn error_rule(err: &ProtocolError) -> fpb::RefusalRule {
    match err {
        ProtocolError::Truncated => fpb::RefusalRule::REFUSAL_RULE_TRUNCATED,
        ProtocolError::OverlongVarint => fpb::RefusalRule::REFUSAL_RULE_OVERLONG_VARINT,
        ProtocolError::OverMaxMessage { .. } => fpb::RefusalRule::REFUSAL_RULE_OVER_MAX_MESSAGE,
        ProtocolError::WireDecode(_) => fpb::RefusalRule::REFUSAL_RULE_WIRE_DECODE,
        ProtocolError::UnknownField => fpb::RefusalRule::REFUSAL_RULE_UNKNOWN_FIELD,
        ProtocolError::MissingOneof(_) => fpb::RefusalRule::REFUSAL_RULE_MISSING_ONEOF,
        ProtocolError::MissingRequired(_) => fpb::RefusalRule::REFUSAL_RULE_MISSING_REQUIRED,
        ProtocolError::OutOfRange(_) => fpb::RefusalRule::REFUSAL_RULE_OUT_OF_RANGE,
        ProtocolError::InvalidLength(_) => fpb::RefusalRule::REFUSAL_RULE_INVALID_LENGTH,
        ProtocolError::InvalidPattern(_) => fpb::RefusalRule::REFUSAL_RULE_INVALID_PATTERN,
        ProtocolError::DuplicateItem(_) => fpb::RefusalRule::REFUSAL_RULE_DUPLICATE_ITEM,
        ProtocolError::CursorPixels => fpb::RefusalRule::REFUSAL_RULE_CURSOR_PIXELS,
        ProtocolError::CursorHot => fpb::RefusalRule::REFUSAL_RULE_CURSOR_HOT,
        ProtocolError::SelectionUnique => fpb::RefusalRule::REFUSAL_RULE_SELECTION_UNIQUE,
        ProtocolError::SelectionTooLarge { .. } => {
            fpb::RefusalRule::REFUSAL_RULE_SELECTION_TOO_LARGE
        }
        ProtocolError::RepresentationText => fpb::RefusalRule::REFUSAL_RULE_REPRESENTATION_TEXT,
        ProtocolError::UrlScheme => fpb::RefusalRule::REFUSAL_RULE_URL_SCHEME,
        ProtocolError::UrlInvalid => fpb::RefusalRule::REFUSAL_RULE_URL_INVALID,
        ProtocolError::UrlWithoutHost => fpb::RefusalRule::REFUSAL_RULE_URL_WITHOUT_HOST,
        ProtocolError::PointerButtonsUnique => {
            fpb::RefusalRule::REFUSAL_RULE_POINTER_BUTTONS_UNIQUE
        }
        ProtocolError::ScrollMoveEmpty => fpb::RefusalRule::REFUSAL_RULE_SCROLL_MOVE_EMPTY,
        ProtocolError::DiscreteScrollEmpty => fpb::RefusalRule::REFUSAL_RULE_DISCRETE_SCROLL_EMPTY,
        ProtocolError::TextCommitNul => fpb::RefusalRule::REFUSAL_RULE_TEXT_COMMIT_NUL,
        ProtocolError::AudioSamples(_) => fpb::RefusalRule::REFUSAL_RULE_AUDIO_SAMPLES,
        ProtocolError::TabletButtonsUnique => fpb::RefusalRule::REFUSAL_RULE_TABLET_BUTTONS_UNIQUE,
        ProtocolError::DeliverTextNul => fpb::RefusalRule::REFUSAL_RULE_DELIVER_TEXT_NUL,
    }
}

fn decode_and_reencode(kind: fpb::MessageKind, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    match kind {
        fpb::MessageKind::MESSAGE_KIND_OPENING => Ok(Opening::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_ANSWER => Ok(Answer::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_DOWN => Ok(Down::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_UP => Ok(Up::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_LANE_OPENING => Ok(LaneOpening::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_FRAME => Ok(Frame::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_FROM_PAGE => Ok(FromPage::decode(payload)?.encode()),
        fpb::MessageKind::MESSAGE_KIND_TO_PAGE => Ok(ToPage::decode(payload)?.encode()),
    }
}

fn build_wire_cases() -> fpb::WireCases {
    let mut cases = valid::build_valid_cases();
    cases.extend(refused::build_refused_cases());
    fpb::WireCases {
        cases,
        ..Default::default()
    }
}

#[test]
fn write_fixtures() {
    if std::env::var_os("SKIFF_WRITE_FIXTURES").is_none() {
        return;
    }
    let wire_bytes = build_wire_cases().encode_to_vec();
    std::fs::write(fixture_path("wire.binpb"), wire_bytes).expect("write wire.binpb");
}

#[test]
fn av1_fixture_decodes_and_validates() {
    let bytes = std::fs::read(fixture_path("av1.binpb")).expect("apple/Fixtures/av1.binpb");
    let clip: fpb::Av1Clip = DecodeOptions::new()
        .with_unknown_field_limit(0)
        .decode_from_slice(&bytes)
        .expect("av1.binpb decodes with zero unknown fields");
    assert_eq!(clip.streams.len(), 6);
    assert_eq!(bytes, clip.encode_to_vec());
    for s in &clip.streams {
        assert!(s.width.unwrap() >= 1);
        assert!(s.height.unwrap() >= 1);
        Codec::parse(s.codec.as_deref().unwrap()).expect("valid AV1 codec string");
        assert!(!s.sequence_header.as_deref().unwrap().is_empty());
        assert!(!s.av1c.as_deref().unwrap().is_empty());
        assert!(s.key.as_deref().unwrap().starts_with(&[0x12, 0x00]));
        assert!(s.delta.as_deref().unwrap().starts_with(&[0x12, 0x00]));
    }
}

fn assert_wire_suite_conformance(suite: &fpb::WireCases) {
    let mut names = HashSet::new();
    let mut rules_seen = HashSet::new();
    let mut valid_count = 0usize;
    let mut refused_count = 0usize;

    for case in &suite.cases {
        let name = case.name.as_deref().expect("case name");
        assert!(names.insert(name.to_owned()), "duplicate case name: {name}");
        match (case.input.as_ref().unwrap(), case.verdict.as_ref().unwrap()) {
            (wire_case::Input::Message(msg), wire_case::Verdict::Canonical(want)) => {
                valid_count += 1;
                let kind = msg.kind.unwrap();
                let payload = msg.payload.as_deref().unwrap();
                let got = decode_and_reencode(kind, payload)
                    .unwrap_or_else(|e| panic!("{name}: expected valid, got {e}"));
                assert_eq!(&got, want, "{name}: canonical mismatch");
                // Idempotence: canonical bytes decode and re-encode identically.
                let again = decode_and_reencode(kind, &got)
                    .unwrap_or_else(|e| panic!("{name}: canonical failed re-decode: {e}"));
                assert_eq!(again, got, "{name}: not idempotent");
            }
            (wire_case::Input::Message(msg), wire_case::Verdict::Refused(want_rule)) => {
                refused_count += 1;
                rules_seen.insert(*want_rule);
                let kind = msg.kind.unwrap();
                let payload = msg.payload.as_deref().unwrap();
                match decode_and_reencode(kind, payload) {
                    Ok(_) => panic!("{name}: expected refusal {want_rule:?}, but decoded Ok"),
                    Err(e) => assert_eq!(
                        error_rule(&e),
                        *want_rule,
                        "{name}: wrong refusal rule (got {e})"
                    ),
                }
            }
            (wire_case::Input::Framed(framed), wire_case::Verdict::Canonical(want)) => {
                valid_count += 1;
                let got = unframe_exact(framed)
                    .unwrap_or_else(|e| panic!("{name}: expected valid frame, got {e}"));
                assert_eq!(got, want.as_slice(), "{name}: unframed payload mismatch");
                assert_eq!(
                    frame_bytes(want).unwrap(),
                    *framed,
                    "{name}: re-framed bytes mismatch"
                );
            }
            (wire_case::Input::Framed(framed), wire_case::Verdict::Refused(want_rule)) => {
                refused_count += 1;
                rules_seen.insert(*want_rule);
                match decode_framed_slice(framed) {
                    Ok(_) => panic!("{name}: expected framed refusal {want_rule:?}, got Ok"),
                    Err(e) => assert_eq!(
                        error_rule(&e),
                        *want_rule,
                        "{name}: wrong framed refusal (got {e})"
                    ),
                }
            }
        }
    }

    assert!(
        valid_count >= 80,
        "expected rich valid suite, got {valid_count}"
    );
    assert!(
        refused_count >= 70,
        "expected rich refused suite, got {refused_count}"
    );

    // Assert every single RefusalRule (1..=26) is exercised.
    for raw in 1..=26 {
        let rule = buffa::Enumeration::from_i32(raw).expect("valid RefusalRule");
        assert!(
            rules_seen.contains(&rule),
            "wire suite missing coverage for {rule:?}"
        );
    }
}

#[test]
fn in_memory_wire_cases_conformance_and_full_rule_coverage() {
    let suite = build_wire_cases();
    assert_wire_suite_conformance(&suite);
}

#[test]
fn wire_fixture_conformance_and_full_rule_coverage() {
    let bytes = std::fs::read(fixture_path("wire.binpb"))
        .expect("apple/Fixtures/wire.binpb (regenerate with SKIFF_WRITE_FIXTURES=1)");
    let suite: fpb::WireCases = DecodeOptions::new()
        .with_unknown_field_limit(0)
        .decode_from_slice(&bytes)
        .expect("wire.binpb decodes with zero unknown fields");
    assert_wire_suite_conformance(&suite);
}

#[test]
fn streaming_framer_handles_arbitrary_chunking_and_eof() {
    let msgs = [
        Opening::Join.encode(),
        Opening::Stats.encode(),
        Opening::Open(OpenTarget::External(
            Url::parse("https://example.com/a?x=1").unwrap(),
        ))
        .encode(),
        vec![0xAB; 300],
    ];
    let mut stream = Vec::new();
    for m in &msgs {
        write_framed_bytes(m, &mut stream).unwrap();
    }
    // Feed 1 byte at a time.
    let mut framer = Framer::new();
    let mut got = Vec::new();
    for &b in &stream {
        framer.push(&[b]);
        while let Some(frame) = framer.next_frame().unwrap() {
            got.push(frame.to_vec());
        }
    }
    framer.finish().unwrap();
    assert_eq!(got, msgs);

    // Partial frame at EOF returns Truncated.
    let mut partial = Framer::new();
    partial.push(&[0x05, 0x01, 0x02]);
    assert_eq!(partial.next_frame(), Ok(None));
    assert_eq!(partial.finish(), Err(ProtocolError::Truncated));

    // 5-byte varint cap: 5th byte with continuation bit fails immediately without waiting for byte 6.
    let mut overlong = Framer::new();
    overlong.push(&[0x80; 5]);
    assert_eq!(overlong.next_frame(), Err(ProtocolError::OverlongVarint));

    // Over-max message fails immediately as soon as varint completes.
    let mut huge = Framer::new();
    let mut hdr = Vec::new();
    encode_varint((MAX_MESSAGE + 1) as u64, &mut hdr);
    huge.push(&hdr);
    assert_eq!(
        huge.next_frame(),
        Err(ProtocolError::OverMaxMessage {
            len: (MAX_MESSAGE + 1) as u64
        })
    );

    // Per-message-kind cap rejects oversized payloads immediately on header arrival.
    let mut opening_framer = Framer::with_max_message(MAX_OPENING);
    let mut big_opening = Vec::new();
    encode_varint((MAX_OPENING + 1) as u64, &mut big_opening);
    opening_framer.push(&big_opening);
    assert_eq!(
        opening_framer.next_frame(),
        Err(ProtocolError::OverMaxMessage {
            len: (MAX_OPENING + 1) as u64
        })
    );

    // Oversized backing buffer shrinks back to <= 64 KiB once drained.
    let mut shrink = Framer::new();
    let big_payload = vec![0x42u8; 256 * 1024];
    let framed = frame_bytes(&big_payload).unwrap();
    shrink.push(&framed);
    assert_eq!(shrink.next_frame().unwrap(), Some(big_payload.as_slice()));
    assert!(shrink.capacity() >= 256 * 1024);
    assert_eq!(shrink.next_frame().unwrap(), None);
    assert!(
        shrink.capacity() <= FRAMER_SHRINK_CAP,
        "expected drained framer capacity <= {FRAMER_SHRINK_CAP}, got {}",
        shrink.capacity()
    );
}

/// Pure-Rust FIPS 180-4 SHA-256 used to verify `SchemaDigest::CURRENT` against `proto/skiff.proto`.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[test]
fn capability_debug_is_redacted_and_schema_digest_matches_proto_file() {
    let cap = Capability::from_bytes([0xDE; 32]);
    let dbg = format!("{cap:?}");
    assert!(!dbg.contains("de") && !dbg.contains("DE") && !dbg.contains("222"));

    // Verify our pure-Rust SHA-256 against NIST FIPS 180-4 "abc" vector first.
    assert_eq!(
        sha256(b"abc"),
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]
    );

    let proto_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("proto/skiff.proto");
    let proto_bytes = std::fs::read(&proto_path).expect("read proto/skiff.proto");
    let expected = sha256(&proto_bytes);
    assert_eq!(
        SchemaDigest::CURRENT.as_bytes(),
        &expected,
        "src/proto/digest.rs is out of sync with proto/skiff.proto; rerun proto/generate"
    );
    assert!(SchemaDigest::CURRENT.is_current());
    assert_ne!(SchemaDigest::new([0u8; 32]), SchemaDigest::CURRENT);
}

#[test]
fn deliver_domain_type_enforces_bounds_and_converts_to_selection() {
    let text_deliver = Deliver::text("hello\nworld", true).unwrap();
    assert!(text_deliver.is_text());
    assert!(text_deliver.submit());
    assert_eq!(
        text_deliver.payload(),
        &DeliverPayload::Text("hello\nworld".to_string())
    );
    let text_sel = text_deliver.to_selection();
    assert_eq!(text_sel.representations().len(), 1);
    assert_eq!(text_sel.representations()[0].mime().as_str(), "text/plain");
    assert_eq!(
        text_sel.representations()[0].payload(),
        &RepresentationPayload::Text("hello\nworld".to_string())
    );
    assert_eq!(text_deliver.into_selection(), text_sel);

    let png_bytes = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    let png_deliver = Deliver::png(png_bytes.clone(), false).unwrap();
    assert!(!png_deliver.is_text());
    assert!(!png_deliver.submit());
    let png_sel = png_deliver.to_selection();
    assert_eq!(png_sel.representations().len(), 1);
    assert_eq!(png_sel.representations()[0].mime().as_str(), "image/png");
    assert_eq!(
        png_sel.representations()[0].payload(),
        &RepresentationPayload::Bytes(png_bytes)
    );

    assert_eq!(
        Deliver::text("", false),
        Err(ProtocolError::InvalidLength("deliver.text"))
    );
    assert_eq!(
        Deliver::text("a".repeat(MAX_SELECTION_BYTES + 1), false),
        Err(ProtocolError::InvalidLength("deliver.text"))
    );
    assert_eq!(
        Deliver::text("before\0after", true),
        Err(ProtocolError::DeliverTextNul)
    );
    assert_eq!(
        Deliver::png(vec![], false),
        Err(ProtocolError::InvalidLength("deliver.png"))
    );
    assert_eq!(
        Deliver::png(vec![0u8; MAX_SELECTION_BYTES + 1], true),
        Err(ProtocolError::InvalidLength("deliver.png"))
    );

    let targeted = Deliver::text("routed", true)
        .unwrap()
        .with_target(std::num::NonZeroU64::new(42));
    assert_eq!(targeted.target(), std::num::NonZeroU64::new(42));
    assert_eq!(targeted.byte_len(), 6);
}

#[test]
fn surface_show_and_origin_enforce_length_and_control_char_invariants() {
    let url = Url::parse("https://example.org/surface").unwrap();
    let plain = SurfaceShow::url_only(url.clone());
    assert_eq!(plain.url(), &url);
    assert_eq!(plain.target(), None);
    assert_eq!(plain.origin(), None);

    let full = SurfaceShow::new(
        url.clone(),
        std::num::NonZeroU64::new(9),
        Some("a".repeat(MAX_SURFACE_ORIGIN_BYTES)),
    )
    .unwrap();
    assert_eq!(full.target(), std::num::NonZeroU64::new(9));
    assert_eq!(full.origin().map(str::len), Some(MAX_SURFACE_ORIGIN_BYTES));

    assert_eq!(
        SurfaceShow::new(url.clone(), None, Some(String::new())),
        Err(ProtocolError::InvalidLength("surface_show.origin"))
    );
    assert_eq!(
        SurfaceShow::new(
            url.clone(),
            None,
            Some("a".repeat(MAX_SURFACE_ORIGIN_BYTES + 1))
        ),
        Err(ProtocolError::InvalidLength("surface_show.origin"))
    );
    assert_eq!(
        SurfaceShow::new(url.clone(), None, Some("bad\x07title".to_string())),
        Err(ProtocolError::InvalidLength("surface_show.origin"))
    );
    assert_eq!(
        SurfaceShow::new(url, None, Some("bad\ntitle".to_string())),
        Err(ProtocolError::InvalidLength("surface_show.origin"))
    );
}
