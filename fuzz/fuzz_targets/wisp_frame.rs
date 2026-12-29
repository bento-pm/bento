//! What a browser sends to bento-shell's Wisp server: a frame that is read says what its bytes say, and nothing panics.
#![no_main]

use bytes::Bytes;
use libfuzzer_sys::fuzz_target;

#[expect(dead_code, reason = "the server also writes frames")]
#[path = "../../crates/bento-shell/src/wisp/frame.rs"]
mod frame;

use frame::Frame;

fuzz_target!(|bytes: &[u8]| {
    let Some(read) = frame::read(&Bytes::copy_from_slice(bytes)) else { return };
    let mut again = Vec::new();
    match &read {
        Frame::Connect { stream, tcp, port, host } => {
            again.push(1);
            again.extend(stream.to_le_bytes());
            again.push(if *tcp { 1 } else { 2 });
            again.extend(port.to_le_bytes());
            again.extend(host.as_bytes());
        }
        Frame::Data { stream, data } => {
            again.push(2);
            again.extend(stream.to_le_bytes());
            again.extend(&data[..]);
        }
        Frame::Close { stream } => {
            again.push(4);
            again.extend(stream.to_le_bytes());
            // The reason is not kept.
            again.extend(bytes.get(5..).unwrap_or_default());
        }
    }
    assert_eq!(again, bytes);
});
