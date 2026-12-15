//! Maintainer inspection only. This record does not authenticate the builder.
use std::io::{self, Write};

#[used]
static COMPILED_SOURCE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compiled-source.bin"));
include!(concat!(env!("OUT_DIR"), "/compiled-source-range.rs"));

pub fn print() -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(&COMPILED_SOURCE[JSON_START..JSON_START + JSON_SIZE])?;
    output.write_all(b"\n")
}
