use blent_config::edid::{valid_edid, MAX_EDID_BYTES};

pub(crate) fn property_edid<'a>(lines: impl Iterator<Item = &'a str> + Clone) -> Vec<u8> {
    let mut found = lines.skip_while(|line| line.trim() != "EDID:");
    found.next();
    let rows = found.map(str::trim);
    let extent = rows
        .clone()
        .take_while(|line| line.len() == 32 && line.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .take(MAX_EDID_BYTES / 16 + 1)
        .count()
        * 16;
    if extent > MAX_EDID_BYTES {
        return Vec::new();
    }

    let mut bytes = Vec::with_capacity(extent);
    for row in rows.take(extent / 16) {
        for &[high, low] in row.as_bytes().as_chunks::<2>().0 {
            bytes.push(hex_digit(high) * 16 + hex_digit(low));
        }
    }
    if valid_edid(&bytes) {
        bytes
    } else {
        Vec::new()
    }
}

// Input comes from a validated fixed-width ASCII hex row.
fn hex_digit(byte: u8) -> u8 {
    if byte.is_ascii_digit() {
        byte - b'0'
    } else {
        byte.to_ascii_lowercase() - b'a' + 10
    }
}
