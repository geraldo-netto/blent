//! Release metadata policy shared by synchronous and asynchronous consumers.
pub const API: &str = "https://api.github.com/repos/geraldo-netto/blent/releases/latest";
pub const PAGE: &str = "https://github.com/geraldo-netto/blent/releases/latest";
/// A newline and the three HTTP status digits printed after the response body.
pub const STATUS_TRAILER_BYTES: usize = 4;

pub fn request_arguments(user_agent_header: &str) -> [&str; 10] {
    [
        "-sS",
        "--max-time",
        "4",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        user_agent_header,
        "--write-out",
        "\n%{response_code}",
        API,
    ]
}

fn tag_from_json(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let tag = value.get("tag_name")?.as_str()?;
    (tag.len() <= 128 && crate::version::is_valid(tag)).then(|| tag.to_owned())
}

/// Decode the framed stdout of a completed curl process. Only HTTP success
/// can report a release, and the complete JSON body must be valid UTF-8.
pub fn tag_from_response(response: &[u8]) -> Option<String> {
    let end = response.len().checked_sub(STATUS_TRAILER_BYTES)?;
    let (body, status) = response.split_at(end);
    let [b'\n', b'2', tens, units] = status else {
        return None;
    };
    if !tens.is_ascii_digit() || !units.is_ascii_digit() {
        return None;
    }
    tag_from_json(std::str::from_utf8(body).ok()?)
}

pub fn newer_tag(tag: &str, current: &str) -> Option<String> {
    crate::version::is_newer(tag, current).then(|| crate::version::normalized(tag).to_owned())
}

pub fn newer_from_response(response: &[u8], current: &str) -> Option<String> {
    newer_tag(&tag_from_response(response)?, current)
}

#[cfg(test)]
mod tests {
    #[test]
    fn t2137_release_tag_length_counts_the_original_bytes() {
        for size in [127, 128, 129, 256] {
            let tag = format!("9.0.0+{}", "x".repeat(size - 6));
            let body = serde_json::json!({"tag_name": tag}).to_string();
            let response = format!("{body}\n200");
            assert_eq!(
                super::newer_from_response(response.as_bytes(), "1.0.0").is_some(),
                size <= 128
            );
        }
    }

    #[test]
    fn t374_shared_release_response_contract() {
        for line in include_str!("../../testdata/release-responses.tsv").lines() {
            let parts: Vec<_> = line.split('\t').collect();
            let expected = (parts[2] != "-").then_some(parts[2]);
            let response = format!("{}\n200", parts[0]);
            assert_eq!(
                super::newer_from_response(response.as_bytes(), "1.2.3").as_deref(),
                expected,
                "T374: {line}"
            );
        }
    }

    #[test]
    fn t2460_curl_receipt_requires_complete_status_and_json() {
        for (tail, expected) in [
            ("\n199", false),
            ("\n200", true),
            ("\n299", true),
            ("\n300", false),
            ("\n2x0", false),
            ("\n20 ", false),
            (" 200", false),
            ("", false),
        ] {
            let response = format!("{{\"tag_name\":\"v999.0.0\"}}{tail}");
            assert_eq!(
                super::tag_from_response(response.as_bytes()).is_some(),
                expected,
                "{tail:?}"
            );
        }
        assert!(super::tag_from_response(b"200").is_none());
        assert!(
            super::tag_from_response(b"{\"tag_name\":\"v999.0.0\",\"name\":\"\xff\"}\n200")
                .is_none()
        );
    }
}
