//! Borrowed, allocation-free bounded reads for connection records.
use anyhow::{ensure, Result};

pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    pub(super) fn take(&mut self, count: usize, message: &'static str) -> Result<&'a [u8]> {
        ensure!(count <= self.remaining(), "{message}");
        let start = self.position;
        self.position += count;
        Ok(&self.bytes[start..self.position])
    }

    pub(super) fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    pub(super) fn finish(self, message: &'static str) -> Result<()> {
        ensure!(self.remaining() == 0, "{message}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    #[test]
    fn t2226_borrowed_reader_bounds_fields_and_rejects_trailing_bytes() {
        let mut reader = Reader::new(&[1, 2, 3]);
        assert_eq!(reader.take(2, "truncated field").unwrap(), &[1, 2]);
        assert_eq!(reader.remaining(), 1);
        assert_eq!(reader.take(1, "truncated field").unwrap(), &[3]);
        assert!(reader.finish("trailing bytes").is_ok());

        let mut reader = Reader::new(&[4]);
        assert!(reader.take(2, "truncated field").is_err());
        assert!(reader.finish("trailing bytes").is_err());
    }
}
