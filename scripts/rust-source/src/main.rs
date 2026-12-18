//! Bounded Rust compilation units and exact ordinal-tagged source records.
mod attributes;
mod owners;
mod score;

use std::io::{self, BufRead, Write};
use syn::visit::Visit;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAGIC: &[u8] = b"BLENT-RUST-SOURCE-2\n";
const COUNT_LIMIT: u32 = 32;
const UNIT_LIMIT: usize = 1 << 20;
const REQUEST_LIMIT: usize = 4 << 20;
const RESULT_LIMIT: usize = 4 << 20;
const RESPONSE_LIMIT: usize = 16 << 20;

fn analyze(source: &str) -> std::result::Result<serde_json::Value, syn::Error> {
    let file = syn::parse_file(source)?;
    let bom = source.len() - source.strip_prefix('\u{feff}').unwrap_or(source).len();
    let shebang = file.shebang.as_ref().map_or(0, String::len);
    let mut owners = owners::Owners::new(bom + shebang);
    owners.visit_file(&file);
    Ok(serde_json::json!({"version": 1, "records": owners.records}))
}

fn integer(input: &mut impl io::Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

fn magic(input: &mut impl io::Read) -> io::Result<()> {
    let mut received = [0; MAGIC.len()];
    input.read_exact(&mut received)?;
    if received != MAGIC {
        return Err(io::Error::other("unsupported Rust source request version"));
    }
    Ok(())
}

fn read_unit(input: &mut impl io::Read, remaining: &mut usize) -> io::Result<Vec<u8>> {
    let len = integer(input)? as usize;
    if len > UNIT_LIMIT || len > *remaining {
        return Err(io::Error::other(
            "Rust source request exceeds its byte grant",
        ));
    }
    *remaining -= len;
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

struct Response {
    remaining: usize,
    bytes: Vec<u8>,
}

impl Write for Response {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let available = RESULT_LIMIT.min(self.remaining) - self.bytes.len();
        if data.len() > available {
            return Err(io::Error::other(
                "Rust source response exceeds its byte grant",
            ));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Response {
    fn write_unit(
        &mut self,
        ordinal: u32,
        parsed: serde_json::Value,
        output: &mut impl Write,
    ) -> Result<()> {
        self.bytes.clear();
        serde_json::to_writer(&mut *self, &parsed)?;
        self.remaining -= self.bytes.len();
        output.write_all(&ordinal.to_be_bytes())?;
        output.write_all(&(self.bytes.len() as u32).to_be_bytes())?;
        output.write_all(&self.bytes)?;
        Ok(())
    }
}

fn run(input: &mut impl BufRead, output: &mut impl Write) -> Result<()> {
    magic(input)?;
    let count = integer(input)?;
    if !(1..=COUNT_LIMIT).contains(&count) {
        return Err("Rust source request exceeds its compilation-unit grant".into());
    }
    let mut remaining = REQUEST_LIMIT;
    let mut response = Response {
        remaining: RESPONSE_LIMIT,
        bytes: Vec::new(),
    };
    output.write_all(MAGIC)?;
    output.write_all(&count.to_be_bytes())?;
    for ordinal in 0..count {
        let bytes = read_unit(input, &mut remaining)?;
        let parsed = analyze(std::str::from_utf8(&bytes)?)
            .map_err(|error| format!("source {ordinal}: {error}"))?;
        response.write_unit(ordinal, parsed, output)?;
    }
    if !input.fill_buf()?.is_empty() {
        return Err("trailing bytes in Rust source request".into());
    }
    output.flush()?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run(
        &mut io::stdin().lock(),
        &mut io::BufWriter::new(io::stdout().lock()),
    ) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rust parse error: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
