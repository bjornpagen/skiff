//! Deterministic fixture generators and conformance tests for `apple/Fixtures/av1.binpb`
//! and `apple/Fixtures/wire.binpb` (plus streaming framer & round-trip tests).
//!
//! Run `VOXL_WRITE_FIXTURES=1 cargo test -j 4 write_fixtures` (and `write_keys_fixture` in
//! `src/keys.rs`) to regenerate all `.binpb` fixtures deterministically.

#[path = "fixtures_refused.rs"]
mod refused;
#[path = "fixtures_valid.rs"]
mod valid;

use super::*;
use crate::proto::voxl::fixtures as fpb;
use crate::proto::voxl::fixtures::__buffa::oneof::wire_case;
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
        ProtocolError::LinkScheme => fpb::RefusalRule::REFUSAL_RULE_LINK_SCHEME,
        ProtocolError::LinkUri => fpb::RefusalRule::REFUSAL_RULE_LINK_URI,
        ProtocolError::LinkWithoutHost => fpb::RefusalRule::REFUSAL_RULE_LINK_WITHOUT_HOST,
        ProtocolError::PointerEmpty => fpb::RefusalRule::REFUSAL_RULE_POINTER_EMPTY,
        ProtocolError::PointerButtonsUnique => {
            fpb::RefusalRule::REFUSAL_RULE_POINTER_BUTTONS_UNIQUE
        }
        ProtocolError::ContinuousScrollEmpty => {
            fpb::RefusalRule::REFUSAL_RULE_CONTINUOUS_SCROLL_EMPTY
        }
        ProtocolError::DiscreteScrollEmpty => {
            fpb::RefusalRule::REFUSAL_RULE_DISCRETE_SCROLL_EMPTY
        }
        ProtocolError::TextCommitNul => fpb::RefusalRule::REFUSAL_RULE_TEXT_COMMIT_NUL,
        ProtocolError::TextDeleteEmpty => fpb::RefusalRule::REFUSAL_RULE_TEXT_DELETE_EMPTY,
        ProtocolError::AudioSamples(_) => fpb::RefusalRule::REFUSAL_RULE_AUDIO_SAMPLES,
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

fn unhex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("valid hex"))
        .collect()
}

fn build_av1_clip() -> fpb::Av1Clip {
    let text = std::fs::read_to_string(fixture_path("av1.jsonl")).expect("read av1.jsonl");
    let streams = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).expect("av1.jsonl line is JSON");
            fpb::Av1Stream {
                width: Some(v["width"].as_u64().expect("width") as u32),
                height: Some(v["height"].as_u64().expect("height") as u32),
                codec: Some(v["codec"].as_str().expect("codec").to_owned()),
                level: Some(v["level"].as_u64().expect("level") as u32),
                sequence_header: Some(unhex(
                    v["sequenceHeader"].as_str().expect("sequenceHeader"),
                )),
                av1c: Some(unhex(v["av1C"].as_str().expect("av1C"))),
                key: Some(unhex(v["key"].as_str().expect("key"))),
                delta: Some(unhex(v["delta"].as_str().expect("delta"))),
                ..Default::default()
            }
        })
        .collect();
    fpb::Av1Clip {
        streams,
        ..Default::default()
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
    if std::env::var_os("VOXL_WRITE_FIXTURES").is_none() {
        return;
    }
    let av1_bytes = build_av1_clip().encode_to_vec();
    std::fs::write(fixture_path("av1.binpb"), av1_bytes).expect("write av1.binpb");

    let wire_bytes = build_wire_cases().encode_to_vec();
    std::fs::write(fixture_path("wire.binpb"), wire_bytes).expect("write wire.binpb");
}

#[test]
fn av1_fixture_decodes_and_matches_jsonl() {
    let bytes = std::fs::read(fixture_path("av1.binpb"))
        .expect("apple/Fixtures/av1.binpb (regenerate with VOXL_WRITE_FIXTURES=1)");
    let clip: fpb::Av1Clip = DecodeOptions::new()
        .with_unknown_field_limit(0)
        .decode_from_slice(&bytes)
        .expect("av1.binpb decodes with zero unknown fields");
    let expected = build_av1_clip();
    assert_eq!(clip.streams.len(), 6);
    assert_eq!(clip, expected);
    assert_eq!(bytes, expected.encode_to_vec());
    for s in &clip.streams {
        assert!(s.width.unwrap() >= 1);
        assert!(s.height.unwrap() >= 1);
        Codec::parse(s.codec.as_deref().unwrap()).expect("valid AV1 codec string");
        assert!(s.key.as_deref().unwrap().starts_with(&[0x12, 0x00]));
        assert!(s.delta.as_deref().unwrap().starts_with(&[0x12, 0x00]));
    }
}

#[test]
fn wire_fixture_conformance_and_full_rule_coverage() {
    let bytes = std::fs::read(fixture_path("wire.binpb"))
        .expect("apple/Fixtures/wire.binpb (regenerate with VOXL_WRITE_FIXTURES=1)");
    let suite: fpb::WireCases = DecodeOptions::new()
        .with_unknown_field_limit(0)
        .decode_from_slice(&bytes)
        .expect("wire.binpb decodes with zero unknown fields");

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

    assert!(valid_count >= 80, "expected rich valid suite, got {valid_count}");
    assert!(refused_count >= 70, "expected rich refused suite, got {refused_count}");

    // Assert every single RefusalRule (1..=26) is exercised by wire.binpb.
    for raw in 1..=26 {
        let rule = buffa::Enumeration::from_i32(raw).expect("valid RefusalRule");
        assert!(
            rules_seen.contains(&rule),
            "wire.binpb missing coverage for {rule:?}"
        );
    }
}

#[test]
fn streaming_framer_handles_arbitrary_chunking_and_eof() {
    let msgs = [
        Opening::Join.encode(),
        Opening::Stats.encode(),
        Opening::Open(Link::parse("https://example.com/a?x=1").unwrap()).encode(),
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

    // Overlong varint fails immediately without waiting for more bytes.
    let mut overlong = Framer::new();
    overlong.push(&[0x80; 10]);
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
}

#[test]
fn capability_debug_is_redacted_and_schema_digest_matches_proto_file() {
    let cap = Capability::from_bytes([0xDE; 32]);
    let dbg = format!("{cap:?}");
    assert!(!dbg.contains("de") && !dbg.contains("DE") && !dbg.contains("222"));
    assert!(SchemaDigest::CURRENT.is_current());
    assert_ne!(SchemaDigest::new([0u8; 32]), SchemaDigest::CURRENT);
}
