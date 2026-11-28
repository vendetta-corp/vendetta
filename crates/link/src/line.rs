//! The envelope: one JSON line, bounded by [`MAX_LINE`].

use crate::pipes::Pipe;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::io::{BufRead, Read};

/// The longest line either end writes: a payload and its envelope. A reply's
/// images, 16 MiB, fit base64.
pub const MAX_LINE: usize = 48 * 1024 * 1024;

/// One line. `Other` is the link user's own lines, which name no channel's
/// tag: `open`, `frame`, `close`, `closed`, and `pipe` are the envelope's.
#[derive(Debug)]
pub enum Line<X> {
    /// The sender opens channel `c`, a number of its own.
    Open {
        c: u32,
    },
    /// One payload on channel `c`, either way, carried verbatim.
    Frame {
        c: u32,
        frame: Box<RawValue>,
    },
    /// The end that opened `c` ends it.
    Close {
        c: u32,
    },
    /// The end that accepted `c` ended it, or refused it.
    Closed {
        c: u32,
        error: Option<String>,
    },
    Pipe(Pipe),
    Other(X),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum In {
    Open {
        c: u32,
    },
    Frame {
        c: u32,
        frame: Box<RawValue>,
    },
    Close {
        c: u32,
    },
    Closed {
        c: u32,
        #[serde(default)]
        error: Option<String>,
    },
    Pipe(Pipe),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Out<'a> {
    Open {
        c: u32,
    },
    Frame {
        c: u32,
        frame: &'a RawValue,
    },
    Close {
        c: u32,
    },
    Closed {
        c: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<&'a str>,
    },
    Pipe(&'a Pipe),
}

impl<X: Serialize + DeserializeOwned> Line<X> {
    /// Reads one line: the envelope's, else the user's.
    pub fn parse(line: &[u8]) -> Result<Self> {
        match serde_json::from_slice::<In>(line) {
            Ok(envelope) => Ok(match envelope {
                In::Open { c } => Line::Open { c },
                In::Frame { c, frame } => Line::Frame { c, frame },
                In::Close { c } => Line::Close { c },
                In::Closed { c, error } => Line::Closed { c, error },
                In::Pipe(pipe) => Line::Pipe(pipe),
            }),
            Err(envelope) => serde_json::from_slice::<X>(line)
                .map(Line::Other)
                .map_err(|_| envelope.into()),
        }
    }

    /// The line's bytes, without its newline.
    pub fn to_vec(&self) -> Result<Vec<u8>> {
        let out = match self {
            Line::Open { c } => Out::Open { c: *c },
            Line::Frame { c, frame } => Out::Frame { c: *c, frame },
            Line::Close { c } => Out::Close { c: *c },
            Line::Closed { c, error } => Out::Closed {
                c: *c,
                error: error.as_deref(),
            },
            Line::Pipe(pipe) => Out::Pipe(pipe),
            Line::Other(other) => return Ok(serde_json::to_vec(other)?),
        };
        Ok(serde_json::to_vec(&out)?)
    }
}

/// A `frame` line for payload `frame`, one JSON value's bytes, copied as
/// they are: the link never reads a payload.
pub fn frame_line(c: u32, frame: &[u8]) -> Vec<u8> {
    let mut line = Vec::with_capacity(frame.len() + 32);
    line.extend_from_slice(format!("{{\"frame\":{{\"c\":{c},\"frame\":").as_bytes());
    line.extend_from_slice(frame);
    line.extend_from_slice(b"}}");
    line
}

/// Reads one line of at most [`MAX_LINE`] bytes, its newline included; `None` at a clean end.
pub fn read_line<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    ensure!(line.len() <= MAX_LINE, "Link line is too large");
    ensure!(line.ends_with(b"\n"), "Link ended inside a line");
    line.pop();
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case", deny_unknown_fields)]
    enum Mine {
        Ping { id: u64 },
    }

    fn parse(value: Value) -> Result<Line<Mine>> {
        Line::parse(&serde_json::to_vec(&value).unwrap())
    }

    fn round(line: &Line<Mine>) -> Value {
        serde_json::from_slice(&line.to_vec().unwrap()).unwrap()
    }

    #[test]
    fn envelopes_have_their_documented_shape() {
        for value in [
            json!({"open":{"c":1}}),
            json!({"close":{"c":2}}),
            json!({"closed":{"c":3}}),
            json!({"closed":{"c":3,"error":"no"}}),
            json!({"pipe":{"eof":{"s":4}}}),
            json!({"frame":{"c":5,"frame":{"type":"request","id":7,"params":{"a":[1,2]}}}}),
            json!({"ping":{"id":9}}),
        ] {
            assert_eq!(round(&parse(value.clone()).unwrap()), value);
        }
        assert!(matches!(
            parse(json!({"ping":{"id":9}})).unwrap(),
            Line::Other(Mine::Ping { id: 9 })
        ));
        // Unknown tags and fields are refused, the envelope's and the user's.
        for bad in [
            json!({"open":{"c":1,"x":2}}),
            json!({"exec":{"c":1}}),
            json!({"ping":{"id":1,"x":2}}),
            json!({"frame":{"c":1}}),
            json!([1]),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn payloads_cross_verbatim() {
        // Any JSON value, spacing and key order kept, read as the far end wrote it.
        let payload = br#"{"z": 1,  "a":[true,null,"\u00e9"]}"#;
        let line = frame_line(3, payload);
        let Line::Frame { c, frame } = Line::<Mine>::parse(&line).unwrap() else {
            panic!("not a frame");
        };
        assert_eq!((c, frame.get().as_bytes()), (3, &payload[..]));
        assert_eq!(
            Line::<Mine>::Frame { c, frame }.to_vec().unwrap(),
            frame_line(3, payload)
        );
    }

    #[test]
    fn lines_are_bounded() {
        let mut ok = std::io::Cursor::new(b"{}\n{\"a\":1}\n".to_vec());
        assert_eq!(read_line(&mut ok).unwrap().unwrap(), b"{}");
        assert_eq!(read_line(&mut ok).unwrap().unwrap(), b"{\"a\":1}");
        assert!(read_line(&mut ok).unwrap().is_none());
        let mut partial = std::io::Cursor::new(b"{}".to_vec());
        assert!(read_line(&mut partial).is_err());
        let mut long = vec![b' '; MAX_LINE + 1];
        long.push(b'\n');
        assert!(read_line(&mut std::io::Cursor::new(long)).is_err());
        // The newline counts.
        let mut longest = vec![b' '; MAX_LINE - 1];
        longest.push(b'\n');
        assert_eq!(
            read_line(&mut std::io::Cursor::new(longest))
                .unwrap()
                .unwrap()
                .len(),
            MAX_LINE - 1
        );
    }
}
