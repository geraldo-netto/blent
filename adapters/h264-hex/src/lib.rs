//! Borrowed hexadecimal rendering for h264-reader diagnostics.
//! A view lives only as long as its input. Formatting streams at most
//! two hexadecimal digits and one separator per byte for the caller's `{:02x}`.
#![no_std]

use core::fmt;

/// The formatting operation h264-reader calls on byte slices.
pub trait AsHex {
    fn plain_hex(&self, spaced: bool) -> HexBytes<'_>;

    /// h264-reader uses bracketed output for its RBSP test diagnostics.
    fn as_hex(&self) -> BracketedBytes<'_> {
        BracketedBytes(self.plain_hex(true))
    }
}

/// A view of the bytes for the duration of one formatting operation.
pub struct HexBytes<'a> {
    bytes: &'a [u8],
    spaced: bool,
}

impl AsHex for [u8] {
    fn plain_hex(&self, spaced: bool) -> HexBytes<'_> {
        HexBytes {
            bytes: self,
            spaced,
        }
    }
}

/// A spaced byte view enclosed in square brackets.
pub struct BracketedBytes<'a>(HexBytes<'a>);

impl fmt::LowerHex for BracketedBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        fmt::LowerHex::fmt(&self.0, f)?;
        f.write_str("]")
    }
}

impl fmt::LowerHex for HexBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.bytes.iter().enumerate() {
            if self.spaced && index > 0 {
                f.write_str(" ")?;
            }
            fmt::LowerHex::fmt(byte, f)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use self::std::format;
    use super::*;
    use core::fmt::Write;

    #[test]
    fn t1463_formats_every_byte_and_separates_only_neighbors() {
        let values: [u8; 256] = core::array::from_fn(|n| n as u8);
        for length in [0, 1, 2, 15, 16, 255, 256] {
            let bytes = &values[..length];
            let pairs: self::std::vec::Vec<_> =
                bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(format!("{:02x}", bytes.plain_hex(false)), pairs.concat());
            assert_eq!(format!("{:02x}", bytes.plain_hex(true)), pairs.join(" "));
            assert_eq!(
                format!("{:02x}", bytes.as_hex()),
                format!("[{}]", pairs.join(" "))
            );
        }
    }

    struct LimitedOutput(usize);

    impl Write for LimitedOutput {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0 = self.0.checked_sub(text.len()).ok_or(fmt::Error)?;
            Ok(())
        }
    }

    #[test]
    fn t1463_formatter_propagates_output_failure_at_each_boundary() {
        let value = [0x12, 0xab, 0xff];
        let expected = "12 ab ff";
        for budget in 0..=expected.len() + 2 {
            let mut output = LimitedOutput(budget);
            assert_eq!(
                write!(output, "{:02x}", value.as_hex()).is_ok(),
                budget == expected.len() + 2
            );
        }
        for budget in 0..=expected.len() {
            let mut output = LimitedOutput(budget);
            assert_eq!(
                write!(output, "{:02x}", value.plain_hex(true)).is_ok(),
                budget == expected.len()
            );
        }
    }
}
