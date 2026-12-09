//! Tests for AV1 level selection, codec strings, and temporal unit delimiting.

use super::config::{Row, LEVELS};
use super::{undelimited, Level, Shape, Stream, Undelimited, Unleveled, TEMPORAL_DELIMITER};
use crate::xorshift::Xorshift;
use std::collections::BTreeSet;
use std::num::NonZeroUsize;

fn within(shape: Shape, row: &Row) -> bool {
    let samples = u64::from(shape.width) * u64::from(shape.height);
    samples <= row.picture
        && shape.width <= row.width
        && shape.height <= row.height
        && samples * u64::from(crate::video::FRAMERATE) <= row.display_rate
}

fn shapes_at_the_bounds(rng: &mut Xorshift) -> Vec<Shape> {
    let rate = u64::from(crate::video::FRAMERATE);
    let mut shapes = Vec::new();
    for row in &LEVELS {
        for samples in [row.picture, row.display_rate / rate] {
            let width = 2 * rng.range(320, 4096) as u32;
            let height = (samples / u64::from(width)) as u32 & !1;
            shapes.extend([0, 2].map(|more| Shape {
                width,
                height: height + more,
            }));
        }
        let side = 2 * rng.range(8, 240) as u32;
        shapes.extend([0, 2].map(|more| Shape {
            width: row.width + more,
            height: side,
        }));
        shapes.extend([0, 2].map(|more| Shape {
            width: side,
            height: row.height + more,
        }));
    }
    shapes
}

#[test]
fn a_stream_is_the_lowest_level_that_holds_it() {
    let knee = Stream::new(
        Shape {
            width: 3024,
            height: 1898,
        },
        NonZeroUsize::new(8).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (knee.codec(), 1 << knee.log2_tiles, knee.threads),
        ("av01.0.13M.08".to_string(), 8, 8)
    );
    assert_eq!(knee.protocol_codec().as_str(), "av01.0.13M.08");

    for ((width, height), level) in [((1920, 1080), 9), ((3840, 2160), 13)] {
        let example = Stream::new(Shape { width, height }, NonZeroUsize::MIN).unwrap();
        assert_eq!(example.level, Level(level), "{width}x{height}");
    }

    let mut rng = Xorshift::new(0x3c6e_f372_fe94_f82b);
    let (mut levels, mut refused) = (BTreeSet::new(), 0);
    for _ in 0..50 {
        for shape in shapes_at_the_bounds(&mut rng) {
            let cores = NonZeroUsize::new(rng.range(1, 65) as usize).unwrap();
            let lowest = LEVELS.iter().find(|r| within(shape, r));
            let row = match (Stream::new(shape, cores), lowest) {
                (Ok(stream), Some(row)) => {
                    assert_eq!(stream.level, row.level, "{shape:?}");
                    assert_eq!(stream.codec(), format!("av01.0.{:02}M.08", row.level.0));
                    assert_eq!(stream.protocol_codec().as_str(), stream.codec());
                    let room = row.tile_columns.min(shape.width.div_ceil(64));
                    let tiles = 1 << stream.log2_tiles;
                    assert!(tiles <= room && 2 * tiles > room, "{shape:?}");
                    assert_eq!(stream.threads as usize, (tiles as usize).min(cores.get()));
                    row
                }
                (Err(Unleveled(s)), None) => {
                    assert_eq!(s, shape);
                    refused += 1;
                    continue;
                }
                (got, want) => panic!("{shape:?}: {got:?}, the lowest holding {want:?}"),
            };
            levels.insert(row.level);
        }
    }
    assert!(
        levels.len() == LEVELS.len() && refused > 0,
        "{levels:?}, {refused} refused"
    );
}

#[test]
fn a_sample_is_its_unit_without_the_delimiter() {
    let mut rng = Xorshift::new(0x9216_d5d9_8979_fb1b);
    let mut refused = 0;
    for _ in 0..10_000 {
        let rest: Vec<u8> = (0..rng.below(40)).map(|_| rng.below(256) as u8).collect();
        let delimited = [&TEMPORAL_DELIMITER[..], &rest].concat();
        let got = undelimited(&bytes::Bytes::from(delimited)).unwrap();
        assert_eq!(got[..], rest[..]);
        let other = bytes::Bytes::from(rest.clone());
        match (undelimited(&other), rest.starts_with(&TEMPORAL_DELIMITER)) {
            (Ok(got), true) => assert_eq!(got[..], rest[2..]),
            (Err(Undelimited), false) => refused += 1,
            (Ok(_), false) | (Err(Undelimited), true) => panic!("{rest:02x?}"),
        }
    }
    assert!(refused > 9_000);
}
