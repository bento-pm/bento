//! The frames of Wisp v1 (https://github.com/MercuryWorkshop/wisp-protocol): a type, the stream in four bytes, then what
//! the type takes, numbers with their low byte first. One frame per WebSocket message.

use bytes::Bytes;

pub const HEADER: usize = 5;
const CONNECT: u8 = 1;
const DATA: u8 = 2;
const CONTINUE: u8 = 3;
const CLOSE: u8 = 4;
const TCP: u8 = 1;
/// The longest name DNS has.
const HOST_MAX: usize = 255;

/// What the browser sends.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    /// `tcp` or else UDP.
    Connect {
        stream: u32,
        tcp: bool,
        port: u16,
        host: String,
    },
    Data {
        stream: u32,
        data: Bytes,
    },
    Close {
        stream: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    Ended = 0x02,
    Network = 0x03,
    Invalid = 0x41,
    Unreachable = 0x42,
    TimedOut = 0x43,
    Refused = 0x44,
    Idle = 0x47,
    Blocked = 0x48,
    TooMany = 0x49,
}

/// `None`: not a frame a browser may send.
pub fn read(message: &Bytes) -> Option<Frame> {
    let (&[kind, a, b, c, d], rest) = message.split_first_chunk::<HEADER>()?;
    let stream = u32::from_le_bytes([a, b, c, d]);
    // Stream 0 is the connection itself.
    if stream == 0 {
        return None;
    }
    match kind {
        CONNECT => {
            let (&[transport, low, high], host) = rest.split_first_chunk::<3>()?;
            let host = str::from_utf8(host).ok()?;
            let named = !host.is_empty() && host.len() <= HOST_MAX && host.bytes().all(|b| b.is_ascii_graphic());
            (named && matches!(transport, TCP | 2)).then(|| Frame::Connect {
                stream,
                tcp: transport == TCP,
                port: u16::from_le_bytes([low, high]),
                host: host.to_owned(),
            })
        }
        DATA => Some(Frame::Data { stream, data: message.slice_ref(rest) }),
        CLOSE => Some(Frame::Close { stream }),
        _ => None,
    }
}

fn header(kind: u8, stream: u32) -> [u8; HEADER] {
    let [a, b, c, d] = stream.to_le_bytes();
    [kind, a, b, c, d]
}

/// What the data of a stream starts with.
pub fn data(stream: u32) -> [u8; HEADER] {
    header(DATA, stream)
}

/// `packets` more may be sent on this stream. On stream 0, the first message: on each new one.
pub fn go_on(stream: u32, packets: u32) -> Bytes {
    [&header(CONTINUE, stream)[..], &packets.to_le_bytes()].concat().into()
}

pub fn close(stream: u32, reason: Reason) -> Bytes {
    [&header(CLOSE, stream)[..], &[reason as u8]].concat().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_read_as_the_protocol_lays_them_out() {
        let read = |bytes: &[u8]| read(&Bytes::copy_from_slice(bytes));
        assert_eq!(
            read(b"\x01\x07\0\0\0\x01\xbb\x01example.com"),
            Some(Frame::Connect { stream: 7, tcp: true, port: 443, host: "example.com".into() })
        );
        assert_eq!(read(b"\x02\x07\x01\0\0hi"), Some(Frame::Data { stream: 263, data: Bytes::from_static(b"hi") }));
        assert_eq!(read(b"\x04\x07\0\0\0\x02"), Some(Frame::Close { stream: 7 }));
        for bad in [
            &b""[..],
            b"\x02\x07\0\0",
            b"\x02\0\0\0\0hi",
            b"\x01\x07\0\0\0\x01\xbb",
            b"\x01\x07\0\0\0\x01\xbb\x01",
            b"\x01\x07\0\0\0\x03\xbb\x01a",
            b"\x01\x07\0\0\0\x01\xbb\x01a\nb",
            b"\x01\x07\0\0\0\x01\xbb\x01\xff",
            b"\x03\x07\0\0\0\x01\0\0\0",
            b"\x09\x07\0\0\0",
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
        assert_eq!(go_on(0, 8), &b"\x03\0\0\0\0\x08\0\0\0"[..]);
        assert_eq!(close(7, Reason::Blocked), &b"\x04\x07\0\0\0\x48"[..]);
    }
}
