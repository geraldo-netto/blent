//! T2809 Linux VAAPI adapter for webcam decoding. Devices are candidates only;
//! the paced trial proves that a device decodes correctly before use.
use blent_config::{
    camera::decoding::{Decoder, DecoderCapabilities, HardwareApi, HardwareDecoder},
    linux::gpu::Device,
};
use std::path::PathBuf;

pub struct Vaapi;

impl DecoderCapabilities for Vaapi {
    fn hardware(&self) -> Result<Vec<HardwareDecoder>, String> {
        candidates(
            blent_config::linux::gpu::discover(),
            blent_config::linux::gpu::render_nodes,
        )
    }
}

/// Accessible labelled devices, else accessible render nodes without aliases.
fn candidates(
    devices: Vec<Device>,
    nodes: impl FnOnce() -> Vec<PathBuf>,
) -> Result<Vec<HardwareDecoder>, String> {
    let mut found: Vec<HardwareDecoder> = devices
        .into_iter()
        .filter(|device| device.adapter.accessible)
        .map(|device| decoder(device.node, device.adapter.label))
        .collect();
    if found.is_empty() {
        found = nodes()
            .into_iter()
            .map(|node| {
                let label = node.display().to_string();
                decoder(node, label)
            })
            .collect();
    }
    if found.is_empty() {
        return Err("no accessible VAAPI render node".into());
    }
    Ok(found)
}

fn decoder(node: PathBuf, label: String) -> HardwareDecoder {
    HardwareDecoder {
        api: HardwareApi::Vaapi,
        device: node.display().to_string(),
        label,
    }
}

/// Decoder input options and the filter prefix that downloads hardware frames
/// into the shared software filter chain.
pub(super) fn arguments(decoder: &Decoder) -> (Vec<String>, &'static str) {
    match decoder {
        Decoder::Software => (Vec::new(), ""),
        Decoder::Hardware(hardware) => match hardware.api {
            HardwareApi::Vaapi => (
                [
                    "-hwaccel",
                    "vaapi",
                    "-hwaccel_device",
                    &hardware.device,
                    "-hwaccel_output_format",
                    "vaapi",
                ]
                .map(String::from)
                .to_vec(),
                "hwdownload,format=nv12,",
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blent_config::{encoding::Backend, gpu::Adapter};

    fn device(node: &str, accessible: bool) -> Device {
        Device {
            adapter: Adapter {
                id: format!("vaapi:{node}"),
                label: format!("GPU {node}"),
                backend: Backend::Vaapi,
                accessible,
            },
            node: node.into(),
        }
    }

    #[test]
    fn t2809_accessible_devices_then_render_nodes_then_explicit_absence() {
        let found = candidates(
            vec![
                device("/dev/dri/renderD128", false),
                device("/dev/dri/renderD129", true),
            ],
            || panic!("labelled devices take precedence"),
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].device, "/dev/dri/renderD129");
        assert_eq!(found[0].label, "GPU /dev/dri/renderD129");
        let fallback = candidates(vec![device("/x", false)], || {
            vec!["/dev/dri/renderD130".into()]
        })
        .unwrap();
        assert_eq!(fallback[0].label, "/dev/dri/renderD130");
        assert_eq!(fallback[0].api, HardwareApi::Vaapi);
        assert_eq!(
            candidates(Vec::new(), Vec::new).unwrap_err(),
            "no accessible VAAPI render node"
        );
        let _ = Vaapi.hardware();
    }

    #[test]
    fn t2809_vaapi_downloads_into_the_shared_filter_chain() {
        assert_eq!(arguments(&Decoder::Software), (Vec::new(), ""));
        let (input, prefix) = arguments(&Decoder::Hardware(decoder(
            "/dev/dri/renderD128".into(),
            "GPU".into(),
        )));
        assert_eq!(
            input,
            [
                "-hwaccel",
                "vaapi",
                "-hwaccel_device",
                "/dev/dri/renderD128",
                "-hwaccel_output_format",
                "vaapi"
            ]
        );
        assert_eq!(prefix, "hwdownload,format=nv12,");
    }
}
