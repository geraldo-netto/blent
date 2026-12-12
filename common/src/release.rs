//! Release metadata policy shared by synchronous and asynchronous consumers.
pub const API: &str = "https://api.github.com/repos/geraldo-netto/blent/releases/latest";
pub const PAGE: &str = "https://github.com/geraldo-netto/blent/releases/latest";

pub fn request_arguments(user_agent_header: &str) -> [&str; 8] {
    [
        "-sS",
        "--max-time",
        "4",
        "-H",
        "Accept: application/vnd.github+json",
        "-H",
        user_agent_header,
        API,
    ]
}

pub fn tag_from_json(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let tag = value.get("tag_name")?.as_str()?;
    (tag.len() <= 128 && crate::version::is_valid(tag)).then(|| tag.to_owned())
}

pub fn newer_tag(tag: &str, current: &str) -> Option<String> {
    crate::version::is_newer(tag, current).then(|| {
        tag.trim()
            .strip_prefix('v')
            .unwrap_or(tag.trim())
            .to_owned()
    })
}

pub fn newer_from_json(body: &str, current: &str) -> Option<String> {
    newer_tag(&tag_from_json(body)?, current)
}

#[cfg(test)]
mod tests {
    #[test]
    fn t2137_release_tag_length_counts_the_original_bytes() {
        for size in [127, 128, 129, 256] {
            let tag = format!("9.0.0+{}", "x".repeat(size - 6));
            let body = serde_json::json!({"tag_name": tag}).to_string();
            assert_eq!(
                super::newer_from_json(&body, "1.0.0").is_some(),
                size <= 128
            );
        }
    }

    #[test]
    fn t374_shared_release_response_contract() {
        for line in include_str!("../../testdata/release-responses.tsv").lines() {
            let parts: Vec<_> = line.split('\t').collect();
            let expected = (parts[2] != "-").then_some(parts[2]);
            assert_eq!(
                super::newer_from_json(parts[0], "1.2.3").as_deref(),
                expected,
                "T374: {line}"
            );
        }
    }
}
