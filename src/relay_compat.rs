//! Temporary test-only compatibility shim keeping untouched `src/relay/` tests compiling
//! on `cutover/daemon` until the parallel `cutover/relay` PR merges and removes `src/wire.rs`.

#[derive(Clone, Debug, PartialEq)]
pub struct Hello {
    pub codec: String,
    pub resize: Resize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resize {
    pub scale: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServerMessage {
    Hello(Hello),
    Clip { d: String },
    Mic { on: bool },
    Open(crate::open::Link),
}

impl ServerMessage {
    pub fn json(&self) -> String {
        let mut o = Object::new(match self {
            ServerMessage::Hello(_) => "hello",
            ServerMessage::Clip { .. } => "clip",
            ServerMessage::Mic { .. } => "mic",
            ServerMessage::Open(_) => "open",
        });
        match self {
            ServerMessage::Hello(Hello { codec, resize: r }) => {
                o.text("codec", codec);
                let mut resize = Object::empty();
                resize.raw("scale", &float(r.scale));
                o.raw("resize", &resize.end());
            }
            ServerMessage::Clip { d } => o.text("d", d),
            ServerMessage::Mic { on } => o.raw("on", &on.to_string()),
            ServerMessage::Open(link) => o.text("link", link.text()),
        }
        o.end()
    }
}

struct Object(String);

impl Object {
    fn new(kind: &str) -> Object {
        let mut o = Object::empty();
        o.text("t", kind);
        o
    }
    fn empty() -> Object {
        Object(String::from("{"))
    }
    fn raw(&mut self, name: &str, value: &str) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        quote(&mut self.0, name);
        self.0.push(':');
        self.0.push_str(value);
    }
    fn text(&mut self, name: &str, value: &str) {
        let mut v = String::with_capacity(value.len() + 2);
        quote(&mut v, value);
        self.raw(name, &v);
    }
    fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let n = u32::from(c) as usize;
                out.push_str("\\u00");
                out.push(char::from(HEX[n >> 4]));
                out.push(char::from(HEX[n & 15]));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn float(f: f64) -> String {
    match f.is_finite() {
        true => format!("{f:?}"),
        false => "null".into(),
    }
}
