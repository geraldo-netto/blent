//! Cancellation-safe LF framing into the caller's bounded, retained buffer.
use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

#[derive(Debug, PartialEq, Eq)]
pub enum LineEnd {
    Complete,
    Eof,
    Partial,
    Limit,
}

/// Append up to and including LF. Keep consumed bytes on cancellation.
/// The caller clears the buffer after interpreting the completed record.
pub async fn read(
    input: &mut (impl AsyncBufRead + Unpin),
    bytes: &mut Vec<u8>,
    limit: usize,
) -> io::Result<LineEnd> {
    if bytes.len() > limit {
        return Ok(LineEnd::Limit);
    }
    loop {
        let available = input.fill_buf().await?;
        if available.is_empty() {
            return Ok(if bytes.is_empty() {
                LineEnd::Eof
            } else {
                LineEnd::Partial
            });
        }
        let newline = available.iter().position(|&byte| byte == b'\n');
        let length = newline.map_or(available.len(), |index| index + 1);
        if length > limit - bytes.len() {
            return Ok(LineEnd::Limit);
        }
        bytes.extend_from_slice(&available[..length]);
        input.consume(length);
        if newline.is_some() {
            return Ok(LineEnd::Complete);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn t2175_caller_capacity_checked_before_consuming_next_record() {
        for limit in 0..=4 {
            let retained = vec![b'x'; limit + 1];
            let mut bytes = retained.clone();
            let mut input = b"next\n".as_slice();
            assert_eq!(
                read(&mut input, &mut bytes, limit).await.unwrap(),
                LineEnd::Limit
            );
            assert_eq!(input, b"next\n");
            assert_eq!(bytes, retained);
        }
    }
}
