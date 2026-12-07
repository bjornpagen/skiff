//! The vectors the Apple viewer's tests read (apple/Fixtures): every message of the control
//! stream and the lane, and the daemon's messages for the page, each as this crate writes it
//! and with what this crate reads of it, over generated cases; and bytes this crate refuses,
//! with why. The viewer in apple/ is the relay and the page in one, so its reader must read
//! each of these as stated and its writer write the same bytes.
//!
//! wire.jsonl is written from seeds alone: a test makes it again and fails if the file
//! differs. av1.jsonl holds what libaom coded, which another libaom codes otherwise, so it is
//! written once and a test holds what is in it to this crate's own word of it. Both are
//! written by the ignored tests here:
//!   cargo test -- --ignored the_apple_vectors

use super::super::{Connected, End, Greeting, Open, Standing};
use crate::av1;
use crate::event::Bin;
use crate::hub::{FilesConfig, Hello, Resize, ServerMessage, Startup};
use crate::session::control::Audio;
use crate::wire::{
    self, Byte, Capability, Coding, Down, Frame, Framer, Header, Holds, Malformed, Pipe, Sequence,
    Track, Up, Version,
};
use crate::xorshift::Xorshift;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

/// A fixture of the Apple viewer's tests, by its name.
fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("apple/Fixtures")
        .join(name)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(digits: &str) -> Vec<u8> {
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap())
        .collect()
}

/// Text as a vector says it: its UTF-8 in hex, so that no reader of the vectors' JSON
/// stands between a text and its bytes (one drops a byte-order mark, another an escape).
fn utf8(text: &str) -> String {
    hex(text.as_bytes())
}

fn bytes(rng: &mut Xorshift, n: u64) -> Vec<u8> {
    (0..n).map(|_| rng.next() as u8).collect()
}

/// Text of any scalars: ASCII, the controls among it, and the planes above.
fn text(rng: &mut Xorshift, most: u64) -> String {
    (0..rng.below(most))
        .map(|_| {
            let scalar = match rng.below(4) {
                0 => rng.below(0x80),
                1 => rng.range(0x80, 0x800),
                2 => rng.range(0x800, 0xD800),
                3.. => rng.range(0x1_0000, 0x11_0000),
            };
            char::from_u32(scalar as u32).expect("no surrogate is drawn")
        })
        .collect()
}

/// A number of any size: a random one, shifted right by a random amount.
fn any(rng: &mut Xorshift) -> u32 {
    let shift = rng.next() % 64;
    (rng.next() >> shift) as u32
}

/// Why bytes are no message, as a vector says it.
fn why(e: Malformed) -> Value {
    match e {
        Malformed::Truncated => json!("truncated"),
        Malformed::Trailing => json!("trailing"),
        Malformed::Tag(tag) => json!({ "tag": tag }),
        Malformed::Track(track) => json!({ "track": track }),
        Malformed::Flags(flags) => json!({ "flags": flags }),
        Malformed::NoPicture => json!("noPicture"),
        Malformed::Utf8 => json!("utf8"),
        Malformed::Long(length) => json!({ "long": length }),
    }
}

/// A vector: the bytes, and what a reader of `kind` makes of them, a message (`is`) or a
/// refusal (`why`).
fn vector(kind: &str, b: &[u8], read: Result<Value, Malformed>) -> Value {
    match read {
        Ok(is) => json!({ "kind": kind, "bytes": hex(b), "is": is }),
        Err(e) => json!({ "kind": kind, "bytes": hex(b), "why": why(e) }),
    }
}

fn holds(holds: Holds) -> Value {
    match holds {
        Holds::Nothing => json!("nothing"),
        Holds::Through(Version(version)) => json!({ "through": version }),
    }
}

/// The daemon's message to the relay `b` is, as `Down::decode` reads it.
fn down(b: &[u8]) -> Value {
    let read = Down::decode(b).map(|down| match down {
        Down::Capability(capability) => json!({ "capability": hex(capability.keep().bytes()) }),
        Down::Attached => json!("attached"),
        Down::Text(text) => json!({ "text": utf8(text) }),
        Down::Binary(binary) => json!({ "binary": hex(binary) }),
    });
    vector("down", b, read)
}

/// The relay's message to the daemon `b` is, as `Up::decode` reads it.
fn up(b: &[u8]) -> Value {
    let read = Up::decode(b).map(|up| match up {
        Up::Text(text) => json!({ "text": utf8(text) }),
        Up::Binary(binary) => json!({ "binary": hex(binary) }),
        Up::Took {
            sequence: Sequence(sequence),
        } => json!({ "took": sequence }),
    });
    vector("up", b, read)
}

/// What a lane says its page holds, as `Holds::decode` reads `b`.
fn held(b: &[u8]) -> Value {
    vector("holds", b, Holds::decode(b).map(holds))
}

/// The lane's frame `b` is, as the relay reads one (`Open::frame`): its name, the page's
/// message, which is the frame without its name, and of an update what its header says, its
/// picture, and what the page holds of the stream once it took it.
fn frame(b: &[u8]) -> Value {
    let mut open = Open {
        stream: tokio::io::empty(),
        framer: Framer::new(),
        read: Vec::new(),
        standing: Standing::Unconfirmed,
    };
    open.framer.push(&(b.len() as u32).to_be_bytes());
    open.framer.push(b);
    let read = match open.frame() {
        Ok(Some((Sequence(sequence), page, shows))) => {
            let frame = Frame::decode(b).expect("the relay read it");
            let carries = match frame.track {
                Track::Video => {
                    let update = Header::read(frame.bytes).expect("the relay read it");
                    let header = update.header.bytes();
                    json!({ "video": {
                        "coding": match update.header.coding {
                            Coding::Key => "key",
                            Coding::Delta => "delta",
                        },
                        "version": update.header.version.0,
                        "pipe": u32::from_be_bytes([header[5], header[6], header[7], header[8]]),
                        "picture": hex(update.picture),
                        "holds": holds(shows.expect("an update is what the page holds")),
                    } })
                }
                Track::Audio => {
                    assert_eq!(shows, None, "a packet is nothing the page holds");
                    json!({ "audio": hex(frame.bytes) })
                }
            };
            Ok(json!({ "sequence": sequence, "page": hex(&page), "carries": carries }))
        }
        Ok(None) => panic!("a whole frame was pushed"),
        Err(end) => {
            let said = end.to_string();
            let End::Lane(e) = end else {
                panic!("a frame is read or malformed: {said}")
            };
            Err(e)
        }
    };
    vector("frame", b, read)
}

/// The kinds of message the two streams carry, each with its reader.
const KINDS: [fn(&[u8]) -> Value; 4] = [down, up, held, frame];
const DOWN: usize = 0;
const UP: usize = 1;
const HOLDS: usize = 2;
const FRAME: usize = 3;

/// A message of the kind at `kind` in `KINDS`, as this crate writes it, without its length.
fn written(kind: usize, rng: &mut Xorshift) -> Vec<u8> {
    let mut out = Vec::new();
    match kind {
        DOWN => {
            match rng.below(4) {
                0 => {
                    let key: [u8; wire::CAPABILITY] = bytes(rng, 32).try_into().unwrap();
                    Down::Capability(Capability::presented(&key).lend()).encode(&mut out)
                }
                1 => Down::Attached.encode(&mut out),
                2 => Down::Text(&text(rng, 24)).encode(&mut out),
                3.. => {
                    let n = rng.below(40);
                    Down::Binary(&bytes(rng, n)).encode(&mut out)
                }
            }
            out.split_off(wire::PREFIX)
        }
        UP => {
            match rng.below(3) {
                0 => Up::Text(&text(rng, 24)).encode(&mut out),
                1 => {
                    let n = rng.below(40);
                    Up::Binary(&bytes(rng, n)).encode(&mut out)
                }
                2.. => Up::Took {
                    sequence: Sequence(any(rng)),
                }
                .encode(&mut out),
            }
            out.split_off(wire::PREFIX)
        }
        HOLDS => {
            match rng.below(2) {
                0 => Holds::Nothing,
                1.. => Holds::Through(Version(any(rng))),
            }
            .encode(&mut out);
            out
        }
        FRAME.. => {
            let sequence = Sequence(any(rng));
            match rng.below(3) {
                0 => {
                    let n = rng.below(40);
                    Frame::encode(sequence, Track::Audio, &bytes(rng, n), &mut out)
                }
                1.. => {
                    let header = Header {
                        coding: Coding::ALL[rng.below(2) as usize],
                        version: Version(any(rng)),
                        pipe: Pipe::of(std::time::Duration::from_micros(100 * u64::from(any(rng)))),
                    };
                    let n = rng.range(1, 40);
                    let update = [&header.bytes()[..], &bytes(rng, n)].concat();
                    Frame::encode(sequence, Track::Video, &update, &mut out)
                }
            }
            out.split_off(wire::PREFIX)
        }
    }
}

/// A lane's first bytes, as the relay writes them when it attaches one
/// (`Connected::attach`): what the daemon's end of the stream read.
fn opening(rng: &mut Xorshift) -> Value {
    let key: [u8; wire::CAPABILITY] = bytes(rng, 32).try_into().unwrap();
    let key = Capability::presented(&key);
    let says = match rng.below(2) {
        0 => Holds::Nothing,
        1.. => Holds::Through(Version(any(rng))),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let sent = runtime.block_on(async {
        let (relay, mut daemon) = tokio::io::duplex(64);
        let connected = Connected {
            stream: relay,
            framer: Framer::new(),
        };
        let open = connected
            .attach(&key, says)
            .await
            .unwrap_or_else(|end| panic!("{end}"));
        drop(open);
        let mut sent = Vec::new();
        daemon
            .read_to_end(&mut sent)
            .await
            .expect("a pipe in memory");
        sent
    });
    json!({
        "kind": "opening",
        "bytes": hex(&sent),
        "capability": hex(key.bytes()),
        "holds": holds(says),
    })
}

/// Messages after their lengths, as a stream brings them in pieces of any size, and the
/// messages `Framer` cuts them back into.
fn stream(rng: &mut Xorshift) -> Value {
    let messages: Vec<Vec<u8>> = (0..rng.range(1, 6))
        .map(|_| written([UP, FRAME][rng.below(2) as usize], rng))
        .collect();
    let mut stream = Vec::new();
    for m in &messages {
        stream.extend_from_slice(&(m.len() as u32).to_be_bytes());
        stream.extend_from_slice(m);
    }
    let (mut framer, mut chunks, mut got, mut at) = (Framer::new(), Vec::new(), Vec::new(), 0);
    while at < stream.len() {
        let end = (at + rng.range(1, 40) as usize).min(stream.len());
        framer.push(&stream[at..end]);
        chunks.push(hex(&stream[at..end]));
        at = end;
        while let Some(m) = framer.frame().expect("a framed stream") {
            got.push(m.to_vec());
        }
    }
    assert_eq!(got, messages);
    json!({
        "kind": "stream",
        "chunks": chunks,
        "messages": messages.iter().map(|m| hex(m)).collect::<Vec<_>>(),
    })
}

/// A length before a message, alone, and what `Framer` makes of it: a message of no bytes,
/// whole; a message to wait for, up to the longest; or, over the longest, a refusal as
/// soon as the length is whole.
fn prefixed(length: usize) -> Value {
    let prefix = (length as u32).to_be_bytes();
    let mut framer = Framer::new();
    framer.push(&prefix);
    match framer.frame() {
        Ok(Some([])) => json!({ "kind": "length", "bytes": hex(&prefix), "is": "empty" }),
        Ok(None) => json!({ "kind": "length", "bytes": hex(&prefix), "is": "waiting" }),
        Err(e) => json!({ "kind": "length", "bytes": hex(&prefix), "why": why(e) }),
        Ok(Some([_, ..])) => panic!("a length alone is no message with bytes"),
    }
}

/// A hello, a clipboard or a microphone word of the daemon's, as it writes one
/// (`ServerMessage::json`), with its fields. A scale is said by its bits: the text holds
/// the float as the daemon wrote it, which is what a reader is held to.
fn said(rng: &mut Xorshift) -> Value {
    let (message, is) = match rng.below(3) {
        0 => {
            let (root, dir) = (text(rng, 16), text(rng, 16));
            let scale = match rng.below(3) {
                0 => 0.5 + rng.below(8) as f64 / 4.0,
                1 => rng.below(1 << 20) as f64 / 1024.0,
                2.. => loop {
                    let drawn = f64::from_bits(rng.next());
                    if drawn.is_finite() {
                        break drawn;
                    }
                },
            };
            let codec = format!("av01.0.{:02}M.08", rng.below(20));
            let sent = rng.below(2) == 0;
            let hello = ServerMessage::Hello(Hello {
                codec: codec.clone(),
                startup: Startup {
                    audio: match sent {
                        true => Audio::Sent,
                        false => Audio::Off,
                    },
                    files: FilesConfig {
                        root: root.clone(),
                        dir: dir.clone(),
                    },
                    resize: Resize { scale },
                },
            });
            let is = json!({ "hello": {
                "codec": utf8(&codec),
                "audio": sent,
                "root": utf8(&root),
                "dir": utf8(&dir),
                "scale": format!("{:016x}", scale.to_bits()),
            } });
            (hello, is)
        }
        1 => {
            let d = text(rng, 24);
            (
                ServerMessage::Clip { d: d.clone() },
                json!({ "clip": utf8(&d) }),
            )
        }
        2.. => {
            let on = rng.below(2) == 0;
            (ServerMessage::Mic { on }, json!({ "mic": on }))
        }
    };
    json!({ "kind": "said", "text": utf8(&message.json()), "is": is })
}

/// Something the desktop opens, as the daemon writes it (`ServerMessage::Open`): a link of
/// the web's schemes, its host and path of the characters a URL holds as they are; or a file
/// by its real path, names of any text, and its media type.
fn opened(rng: &mut Xorshift) -> Value {
    const URLISH: &[u8] = b"abcxyzABZ0189-._~!$&'()*+,;=:@/?#%";
    let urlish = |rng: &mut Xorshift, most: u64| -> String {
        (0..rng.below(most))
            .map(|_| char::from(URLISH[rng.below(URLISH.len() as u64) as usize]))
            .collect()
    };
    let (bytes, is) = match rng.below(2) {
        0 => {
            let scheme = ["http", "https", "HTTPS"][rng.below(3) as usize];
            let host = format!("h{}.example", rng.below(100));
            let link = format!("{scheme}://{host}/{}", urlish(rng, 24));
            let is = json!({ "open": { "link": utf8(&link) } });
            ([&[0][..], link.as_bytes()].concat(), is)
        }
        1.. => {
            // A real path: absolute, each part a name (no separator, no NUL, never `.` or
            // `..`, never empty).
            let path: String = (0..rng.range(1, 4))
                .map(|_| format!("/p{}", text(rng, 8).replace(['/', '\0'], "")))
                .collect();
            let media = text(rng, 12).replace('\0', "");
            let is = json!({ "open": { "file": utf8(&path), "type": utf8(&media) } });
            let bytes = [&[1][..], media.as_bytes(), &[0], path.as_bytes()].concat();
            (bytes, is)
        }
    };
    let target = crate::open::Target::read(&bytes).expect("a target's bytes");
    let text = ServerMessage::Open(target).json();
    json!({ "kind": "said", "text": utf8(&text), "is": is })
}

/// The relay's word that a session ends, as `run` writes it for the page.
fn close(rng: &mut Xorshift) -> Value {
    let why = text(rng, 24);
    let text = json!({ "t": "close", "why": why }).to_string();
    json!({ "kind": "said", "text": utf8(&text), "is": { "close": utf8(&why) } })
}

/// What the relay makes of a text for the page (`Greeting`): refused, a hello and the
/// shared folder it names, or another's, which is the page's alone to read.
fn relayed(text: &str) -> Value {
    let relay = match serde_json::from_str::<Greeting>(text) {
        Ok(Greeting::Hello { files }) => json!({ "hello": utf8(&files.root) }),
        Ok(Greeting::Other) => json!("other"),
        Err(_) => json!("refused"),
    };
    json!({ "kind": "relayed", "text": utf8(text), "relay": relay })
}

/// Texts that are JSON's edges, each a field's value or a whole message: numbers at an
/// f64's ends, escapes whole and broken, halves of surrogate pairs, values nested as deep
/// as serde_json reads and one deeper, members named twice, kinds that are no text.
fn edges() -> Vec<String> {
    let mut texts: Vec<String> = [
        "1e308",
        "1e309",
        "-1e309",
        "1e-400",
        "0e999",
        "01",
        "1.",
        ".5",
        "-",
        "-0",
        "1e",
        "1E+2",
        "0x10",
        "+1",
        "1.5e-7",
        "NaN",
        "Infinity",
        "\"\\u00e9\"",
        "\"\\ud83d\\ude00\"",
        "\"\\ud83d\"",
        "\"\\ude00\"",
        "\"\\ud83d\\u0041\"",
        "\"\\u12\"",
        "\"\\x41\"",
        "\"\\/\"",
        "\"\\b\\f\\n\\r\\t\"",
        "\"a\tb\"",
        "\"\u{7f}\"",
        "\"\u{e9}\"",
        "'a'",
        "nul",
        "True",
        "[1,]",
        "[,1]",
        "{\"a\":1,}",
        "{\"a\"}",
        "{a:1}",
        "[1 2]",
        "",
    ]
    .iter()
    .map(|value| format!("{{\"t\":\"clip\",\"d\":\"x\",\"n\":{value}}}"))
    .collect();
    for digits in [19, 20, 40, 308, 309, 310] {
        texts.push(format!(
            "{{\"t\":\"clip\",\"d\":\"x\",\"n\":{}}}",
            "9".repeat(digits)
        ));
    }
    // The message is one level itself: its field's value nests the rest.
    for depth in [1, 125, 126, 127, 128, 200] {
        for (open, close) in [("[", "]"), ("{\"a\":", "}")] {
            texts.push(format!(
                "{{\"t\":\"clip\",\"d\":\"x\",\"n\":{}1{}}}",
                open.repeat(depth),
                close.repeat(depth)
            ));
        }
    }
    texts.extend(
        [
            "",
            " ",
            "null",
            "true",
            "7",
            "\"hello\"",
            "[]",
            "[{\"t\":\"clip\",\"d\":\"x\"}]",
            "{}",
            "{\"d\":\"no kind\"}",
            "{\"t\":7,\"d\":\"x\"}",
            "{\"t\":null}",
            "{\"t\":[\"clip\"]}",
            "{\"t\":\"clip\"}",
            "{\"t\":\"clip\",\"d\":7}",
            "{\"t\":\"clip\",\"d\":\"a\",\"d\":\"b\"}",
            "{\"t\":\"clip\",\"t\":\"clip\",\"d\":\"x\"}",
            "{\"t\":\"clip\",\"t\":\"mic\",\"d\":\"x\"}",
            "{\"d\":\"x\",\"t\":\"clip\"}",
            " {\"t\" : \"clip\" ,\n\t\"d\":\"x\"}\r\n",
            "{\"t\":\"clip\",\"d\":\"x\"} x",
            "{\"t\":\"clip\",\"d\":\"x\"}{}",
            "\u{feff}{\"t\":\"clip\",\"d\":\"x\"}",
            "{\"t\":\"mic\",\"on\":1}",
            "{\"t\":\"mic\",\"on\":\"true\"}",
            "{\"t\":\"mic\"}",
            "{\"t\":\"close\",\"why\":\"over\"}",
            "{\"t\":\"close\"}",
            "{\"t\":\"Hello\"}",
            "{\"t\":\"other\",\"x\":[1,{\"y\":null}]}",
            "{\"t\":\"hello\"}",
            "{\"t\":\"hello\",\"codec\":\"c\"}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":7,\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":[\"/r\"],\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":[\"/r\",\"d\"],\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":null,\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"files\":{\"root\":\"/s\",\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"root\":\"/s\",\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\",\"dir\":\"e\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"codec\":\"d\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":7,\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":1.5}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":null}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":\"1.5\"}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":true}}",
            "{\"t\":\"hello\",\"codec\":\"c\",\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":7}",
            "{\"files\":{\"root\":\"/r\",\"dir\":\"d\"},\"resize\":{\"scale\":2},\"codec\":\"c\",\"t\":\"hello\",\"more\":[]}",
            "{\"t\":\"open\"}",
            "{\"t\":\"open\",\"link\":\"ftp://h/x\"}",
            "{\"t\":\"open\",\"link\":\"https:x\"}",
            "{\"t\":\"open\",\"link\":7}",
            "{\"t\":\"open\",\"link\":\"https://h/x\",\"file\":\"/a\",\"type\":\"t\"}",
            "{\"t\":\"open\",\"file\":\"relative/a\",\"type\":\"text/html\"}",
            "{\"t\":\"open\",\"file\":\"/a\"}",
            "{\"t\":\"open\",\"file\":\"/a\",\"type\":\"text/html\"}",
            "{\"t\":\"open\",\"link\":\"https://h/x\"}",
        ]
        .map(String::from),
    );
    texts
}

/// A text of the daemon's with one thing wrong, or nothing: a character cut out, put in or
/// changed, or the text cut short.
fn marred(rng: &mut Xorshift) -> String {
    let text = said(rng)["text"]
        .as_str()
        .map(unhex)
        .expect("a message's text");
    let text = String::from_utf8(text).expect("the daemon writes text");
    let mut chars: Vec<char> = text.chars().collect();
    let put = [
        '"', '\\', '{', '}', '[', ']', ',', ':', '0', '9', 'e', '-', '.', ' ', '\n', '\u{1}', 't',
        'u', 'x', 'é',
    ][rng.below(20) as usize];
    let at = rng.below(chars.len() as u64) as usize;
    match rng.below(5) {
        0 => {
            chars.remove(at);
        }
        1 => chars.insert(at, put),
        2 => chars[at] = put,
        3 => chars.truncate(at),
        4.. => {}
    }
    chars.into_iter().collect()
}

/// A cursor's image as the daemon sends it (`send_cursor` in src/desktop.rs, which only a
/// Linux daemon with an X server runs, so its layout is written again here: the type byte,
/// a byte of padding, the width, the height and the hot spot as `u16`, the serial as `u32`,
/// then four bytes a pixel), and the desktop's clipboard image (`publish`: the type byte,
/// then the PNG).
fn shown(rng: &mut Xorshift) -> Value {
    match rng.below(4) {
        0 => {
            let n = rng.range(1, 40);
            let png = bytes(rng, n);
            let message = [&[Bin::ClipImage.byte()][..], &png].concat();
            json!({ "kind": "shown", "bytes": hex(&message), "is": { "clipImage": hex(&png) } })
        }
        // A cursor of no size is the desktop hiding its cursor.
        1 => {
            let (width, height) = [(0, 0), (0, 3), (5, 0)][rng.below(3) as usize];
            let message = cursor(rng, (width, height), &[]);
            json!({ "kind": "shown", "bytes": hex(&message), "is": { "cursor": "hidden" } })
        }
        2.. => {
            let (width, height) = (rng.range(1, 6) as u16, rng.range(1, 6) as u16);
            let rgba = bytes(rng, 4 * u64::from(width) * u64::from(height));
            let message = cursor(rng, (width, height), &rgba);
            let (hot_x, hot_y) = (
                u16::from_be_bytes([message[6], message[7]]),
                u16::from_be_bytes([message[8], message[9]]),
            );
            let serial = u32::from_be_bytes([message[10], message[11], message[12], message[13]]);
            json!({ "kind": "shown", "bytes": hex(&message), "is": { "cursor": {
                "width": width,
                "height": height,
                "hotX": hot_x,
                "hotY": hot_y,
                "serial": serial,
                "rgba": hex(&rgba),
            } } })
        }
    }
}

fn cursor(rng: &mut Xorshift, (width, height): (u16, u16), rgba: &[u8]) -> Vec<u8> {
    let mut message = vec![Bin::Cursor.byte(), 0];
    message.extend_from_slice(&width.to_be_bytes());
    message.extend_from_slice(&height.to_be_bytes());
    message.extend_from_slice(&(any(rng) as u16).to_be_bytes());
    message.extend_from_slice(&(any(rng) as u16).to_be_bytes());
    message.extend_from_slice(&any(rng).to_be_bytes());
    message.extend_from_slice(rgba);
    message
}

/// wire.jsonl: a vector a line.
fn wire_vectors() -> String {
    let mut rng = Xorshift::new(0x6C8E_9CF5_7093_2BD5);
    let mut vectors = Vec::new();
    for case in 0..400 {
        let kind = case % KINDS.len();
        let mut b = written(kind, &mut rng);
        vectors.push(KINDS[kind](&b));
        // The same message with one thing wrong, or bytes of no message at all, as
        // wire.rs's own test draws them: a bit flipped, the end cut, bytes added, or the
        // first byte another.
        if rng.below(4) == 0 {
            let n = rng.below(60);
            b = bytes(&mut rng, n);
        }
        match (rng.below(4), b.len() as u64) {
            (0 | 3.., 0) => {}
            (0, len @ 1..) => b[rng.below(len) as usize] ^= 1 << rng.below(8),
            (1, len) => b.truncate(rng.below(len + 1) as usize),
            (2, _) => b.extend({
                let n = rng.range(1, 9);
                bytes(&mut rng, n)
            }),
            (3.., 1..) => b[0] = rng.below(8) as u8,
        }
        vectors.push(KINDS[kind](&b));
    }
    // Every first byte there is, on each kind's reader: a tag, or none.
    for first in 0..=u8::MAX {
        for kind in [DOWN, UP, HOLDS] {
            let n = [0, 4, 32][rng.below(3) as usize];
            let b = [&[first][..], &bytes(&mut rng, n)].concat();
            vectors.push(KINDS[kind](&b));
        }
    }
    // An update with every flags byte there is, and one cut at each place up to its
    // picture; and a frame of every track byte.
    let update = |rng: &mut Xorshift, flags: u8, len: usize| {
        let n = rng.range(1, 6);
        let whole = [
            &bytes(rng, 4)[..],
            &[Track::Video.byte(), flags],
            &bytes(rng, 8 + n),
        ]
        .concat();
        whole[..len.min(whole.len())].to_vec()
    };
    for flags in 0..=u8::MAX {
        vectors.push(frame(&update(&mut rng, flags, usize::MAX)));
    }
    for cut in 0..=wire::PREFIX + 1 + Header::LEN {
        let flags = rng.below(2) as u8;
        vectors.push(frame(&update(&mut rng, flags, cut)));
    }
    for track in 0..=u8::MAX {
        let n = rng.below(20);
        let b = [&bytes(&mut rng, 4)[..], &[track], &bytes(&mut rng, n)].concat();
        vectors.push(frame(&b));
    }
    for _ in 0..40 {
        vectors.push(opening(&mut rng));
        vectors.push(stream(&mut rng));
    }
    for length in [
        0,
        1,
        wire::MAX_MESSAGE - 1,
        wire::MAX_MESSAGE,
        wire::MAX_MESSAGE + 1,
        u32::MAX as usize,
    ] {
        vectors.push(prefixed(length));
    }
    for _ in 0..120 {
        vectors.push(said(&mut rng));
        vectors.push(shown(&mut rng));
    }
    for _ in 0..40 {
        vectors.push(close(&mut rng));
    }
    for text in edges() {
        vectors.push(relayed(&text));
    }
    for _ in 0..400 {
        vectors.push(relayed(&marred(&mut rng)));
    }
    for _ in 0..60 {
        vectors.push(opened(&mut rng));
    }
    vectors.iter().map(|v| format!("{v}\n")).collect()
}

/// The vectors the Apple viewer's tests read are the ones this crate makes: apple/Fixtures'
/// wire.jsonl is what the seeds draw, line for line. A message or a reader changed here
/// changes the file, which the viewer's tests then read.
#[test]
fn the_apple_vectors_are_this_crates() {
    let committed =
        std::fs::read_to_string(fixture("wire.jsonl")).expect("apple/Fixtures/wire.jsonl");
    assert!(
        committed == wire_vectors(),
        "apple/Fixtures/wire.jsonl is not what this crate writes: \
         `cargo test -- --ignored the_apple_vectors` writes it again"
    );
}

/// Every kind of message, and every way of refusing one, is among the vectors: each reader
/// reads messages and refuses bytes, for every cause it has.
#[test]
fn the_apple_vectors_reach_every_message_and_refusal() {
    let vectors = wire_vectors();
    let mut seen = std::collections::BTreeSet::new();
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).expect("a vector is JSON");
        let kind = v["kind"].as_str().expect("a vector's kind").to_string();
        let arm = |value: &Value| match value {
            Value::String(word) => word.clone(),
            Value::Object(fields) => fields.keys().next().expect("an arm").clone(),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => String::new(),
        };
        let carries = arm(&v["is"]["carries"]);
        for said in [arm(&v["is"]), carries, arm(&v["why"]), arm(&v["relay"])] {
            seen.insert(format!("{kind} {said}"));
        }
    }
    for needed in [
        "down capability",
        "down attached",
        "down text",
        "down binary",
        "down truncated",
        "down trailing",
        "down tag",
        "down utf8",
        "up text",
        "up binary",
        "up took",
        "up truncated",
        "up trailing",
        "up tag",
        "up utf8",
        "holds nothing",
        "holds through",
        "holds truncated",
        "holds trailing",
        "holds tag",
        "frame video",
        "frame audio",
        "frame truncated",
        "frame track",
        "frame flags",
        "frame noPicture",
        "length long",
        "said hello",
        "said clip",
        "said mic",
        "said close",
        "said open",
        "shown cursor",
        "shown clipImage",
        "relayed refused",
        "relayed hello",
        "relayed other",
    ] {
        assert!(seen.contains(needed), "no vector of: {needed}");
    }
}

#[test]
#[ignore = "writes apple/Fixtures/wire.jsonl"]
fn the_apple_vectors_written() {
    std::fs::write(fixture("wire.jsonl"), wire_vectors()).expect("apple/Fixtures/wire.jsonl");
}

/// One picture's planes, I420: a slope across it and a block that moves with `step`, so a
/// second picture codes as a delta of the first.
fn picture(shape: av1::Shape, step: u8) -> [Vec<u8>; 3] {
    let (w, h) = (shape.width as usize, shape.height as usize);
    let luma = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let block = x / 8 == usize::from(step) && y / 8 == usize::from(step);
            match block {
                true => 235,
                false => 16 + ((x + y) * 200 / (w + h)) as u8,
            }
        })
        .collect();
    let chroma = (w / 2) * (h / 2);
    [luma, vec![128; chroma], vec![96 + step; chroma]]
}

fn planes(shape: av1::Shape, picture: &[Vec<u8>; 3]) -> av1::Planes<'_> {
    av1::Planes {
        y: &picture[0],
        u: &picture[1],
        v: &picture[2],
        stride_y: shape.width as usize,
        stride_uv: shape.width as usize / 2,
    }
}

/// The `av1C` box's body in a recording of `key` under `configured`: the stream's
/// AV1CodecConfigurationRecord, as the recorder writes it.
fn av1c(configured: &av1::Configuration, key: &[u8]) -> Vec<u8> {
    let tracks = crate::mp4::Tracks {
        frames: vec![crate::mp4::Frame {
            ms: 0,
            coding: Coding::Key,
            data: bytes::Bytes::copy_from_slice(key),
        }],
        audio: Vec::new(),
    };
    let mp4 = crate::mp4::write(&tracks, configured, 16).expect("a recording of a keyframe");
    let at = mp4
        .windows(4)
        .position(|name| name == b"av1C")
        .expect("the recording's av1C")
        - 4;
    let len = u32::from_be_bytes(mp4[at..at + 4].try_into().unwrap()) as usize;
    mp4[at + 8..at + len].to_vec()
}

/// The shapes av1.jsonl holds a stream of: the smallest a level holds, shapes at levels
/// between, the shape the codec was measured at, and the largest the top level holds.
const SHAPES: [(u32, u32); 6] = [
    (64, 64),
    (640, 360),
    (1280, 720),
    (1920, 1080),
    (3024, 1898),
    (3840, 2160),
];

/// A stream of `shape` as libaom codes one here: its keyframe, a delta after it, and this
/// crate's word of it: its codec, its level, its sequence header, and its `av1C`.
fn av1_sample(shape: av1::Shape) -> Value {
    let stream =
        av1::Stream::new(shape, std::num::NonZeroUsize::MIN).expect("a shape a level holds");
    let (first, second) = (picture(shape, 1), picture(shape, 2));
    let mut key = Vec::new();
    let mut encoder =
        av1::Encoder::start(&stream, &planes(shape, &first), &mut key).expect("libaom codes it");
    let mut delta = Vec::new();
    let coded = encoder
        .encode(&planes(shape, &second), Coding::Delta, &mut delta)
        .expect("libaom codes it");
    assert_eq!(coded, Coding::Delta);
    let configured = encoder.configuration();
    json!({
        "width": shape.width,
        "height": shape.height,
        "codec": stream.codec(),
        "level": configured.level.index(),
        "sequenceHeader": hex(&configured.sequence_header),
        "av1C": hex(&av1c(configured, &key)),
        "key": hex(&key),
        "delta": hex(&delta),
    })
}

/// What av1.jsonl holds is a stream this crate would say the same of: at each of `SHAPES`,
/// its codec and level are the ones this crate gives that shape; its keyframe and its delta
/// begin with the temporal delimiter and its keyframe carries its sequence header; and its
/// `av1C` is what the recorder writes for a stream of that shape, level and sequence
/// header. The units themselves are libaom's as it was when the file was written.
#[test]
fn the_apple_av1_samples_are_streams_of_this_crates() {
    let committed =
        std::fs::read_to_string(fixture("av1.jsonl")).expect("apple/Fixtures/av1.jsonl");
    let samples: Vec<Value> = committed
        .lines()
        .map(|line| serde_json::from_str(line).expect("a sample is JSON"))
        .collect();
    let shapes: Vec<(u32, u32)> = samples
        .iter()
        .map(|s| {
            let side = |name: &str| s[name].as_u64().expect("a side") as u32;
            (side("width"), side("height"))
        })
        .collect();
    assert_eq!(shapes, SHAPES);
    for (sample, (width, height)) in samples.iter().zip(SHAPES) {
        let field = |name: &str| unhex(sample[name].as_str().expect("a field of bytes"));
        let shape = av1::Shape { width, height };
        let stream = av1::Stream::new(shape, std::num::NonZeroUsize::MIN).unwrap();
        assert_eq!(sample["codec"], stream.codec());
        // The level and the shape as a stream of this shape is configured, which only an
        // encoder started on it says; its sequence header is the file's.
        let mut out = Vec::new();
        let encoder = av1::Encoder::start(&stream, &planes(shape, &picture(shape, 1)), &mut out)
            .expect("libaom codes it");
        let configured = av1::Configuration {
            sequence_header: field("sequenceHeader"),
            ..(**encoder.configuration()).clone()
        };
        assert_eq!(sample["level"], configured.level.index());
        let (key, delta) = (field("key"), field("delta"));
        for unit in [&key, &delta] {
            assert!(
                unit.starts_with(&av1::TEMPORAL_DELIMITER),
                "{width}x{height}"
            );
        }
        let header = &configured.sequence_header;
        assert!(
            key.windows(header.len()).any(|w| w == &header[..]),
            "{width}x{height}: the keyframe carries its sequence header"
        );
        assert_eq!(field("av1C"), av1c(&configured, &key), "{width}x{height}");
    }
}

#[test]
#[ignore = "writes apple/Fixtures/av1.jsonl with what this machine's libaom codes"]
fn the_apple_vectors_written_av1() {
    let samples: String = SHAPES
        .iter()
        .map(|&(width, height)| format!("{}\n", av1_sample(av1::Shape { width, height })))
        .collect();
    std::fs::write(fixture("av1.jsonl"), samples).expect("apple/Fixtures/av1.jsonl");
}
