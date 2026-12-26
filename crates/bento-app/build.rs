//! The catalogs in `i18n/` become Rust (ADR-0029). Every language is in the binary: French adds
//! a few kilobytes, and a fetch at launch would show English first.

use std::path::Path;

use rune_i18n::codegen::{Options, generate_with};

fn main() -> std::io::Result<()> {
    let out = std::env::var_os("OUT_DIR").ok_or_else(|| std::io::Error::other("OUT_DIR is not set"))?;
    generate_with(Path::new("i18n"), Path::new(&out), Options::new().with_later(false))
}
