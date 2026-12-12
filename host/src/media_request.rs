//! Validated projection to the independent registration contract. No discovery,
//! native descriptor, process or device work occurs in this boundary adapter.
use anyhow::{ensure, Result};
use blent_config::connection::{
    management::{Credential, Profile, Resource},
    media::valid_credential,
    registration_client::Request,
};
use blent_config::tablets::Identity;

pub fn credential(token: &str) -> Result<Credential> {
    ensure!(valid_credential(token), "invalid media credential");
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&token[index * 2..index * 2 + 2], 16)?;
    }
    Ok(Credential::new(bytes))
}

pub fn request(
    target: Option<Identity>,
    resource: Resource,
    profile: Profile,
    token: &str,
) -> Result<Request> {
    request_with(target, resource, || Ok(profile), token)
}

#[cfg(any(test, all(target_os = "linux", feature = "accessory-transport")))]
pub(crate) fn camera(
    profile: &blent_config::camera::CameraProfile,
    token: &str,
) -> Result<Request> {
    request_with(
        profile.target()?,
        Resource::Camera,
        || profile.invitation_profile().map(Profile::Camera),
        token,
    )
}

fn request_with(
    target: Option<Identity>,
    resource: Resource,
    profile: impl FnOnce() -> Result<Profile>,
    token: &str,
) -> Result<Request> {
    let peer = match target {
        Some(Identity::UsbPeer(peer)) => peer,
        _ if resource == Resource::Camera => {
            anyhow::bail!("USB camera registration requires an explicit USB peer")
        }
        _ => anyhow::bail!("media registration requires an explicit USB peer"),
    };
    ensure!(
        resource != Resource::DisplaySession,
        "media registration requires a media resource"
    );
    let profile = profile()?;
    profile.validate(resource)?;
    Ok(Request {
        peer,
        resource,
        credential: credential(token)?,
        profile,
    })
}

/// The native adapter accepts one validated immutable request. A separate
/// bootstrap token must describe its exact credential before native setup.
#[cfg(any(test, all(target_os = "linux", feature = "accessory-transport")))]
pub(crate) fn validate_original(request: &Request, token: &str) -> Result<()> {
    ensure!(
        request.resource != Resource::DisplaySession,
        "media registration requires a media resource"
    );
    request.profile.validate(request.resource)?;
    let credential = credential(token)?;
    let difference = credential
        .as_bytes()
        .iter()
        .zip(request.credential.as_bytes())
        .fold(0u8, |difference, (first, second)| {
            difference | (first ^ second)
        });
    ensure!(
        difference == 0,
        "media bootstrap differs from original registration credential"
    );
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod camera_tests;

#[cfg(test)]
pub(crate) mod test_support;
