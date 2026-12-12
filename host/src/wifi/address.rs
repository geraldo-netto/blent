//! ADB Wi-Fi endpoint validation and identity normalization.

pub fn valid_address(address: &str) -> bool {
    if address.len() > 253 || address.chars().any(char::is_whitespace) {
        return false;
    }
    if let Ok(endpoint) = address.parse::<std::net::SocketAddr>() {
        return endpoint.port() != 0
            && !endpoint.ip().is_unspecified()
            && !endpoint.ip().is_multicast();
    }
    let Some((host, port)) = address.rsplit_once(':') else {
        return false;
    };
    valid_host(host) && valid_port(port)
}
/// Identity used by in-process reservations, native locks and transport observations.
pub(crate) fn endpoint_key(address: &str) -> String {
    if let Ok(endpoint) = address.parse::<std::net::SocketAddr>() {
        return endpoint.to_string();
    }
    match address.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) => format!("{}:{port}", host.to_ascii_lowercase()),
            Err(_) => address.to_owned(),
        },
        None => address.to_owned(),
    }
}

fn valid_port(port: &str) -> bool {
    port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
}

fn valid_host(host: &str) -> bool {
    host.bytes().any(|b| b.is_ascii_alphabetic()) && host.split('.').all(valid_label)
}
fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
