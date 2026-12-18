// Gates the wasm32 Intel Mesa ANV Gen12 FCV_CCS_E fast-clear pre-fill strictly
// to Linux browsers on Intel Gen12 (WebGPU adapter vendor/architecture or
// WebGL2 ANGLE-Vulkan unmasked renderer with Mesa <= 26.3.x).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostOs {
    Linux,
    Other,
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(crate) fn adapter_has_anv_fast_clear_bug(info: &wgpu::AdapterInfo) -> bool {
    adapter_has_anv_fast_clear_bug_for_host(info, browser_host_os())
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn browser_host_os() -> HostOs {
    let Some(window) = web_sys::window() else {
        return HostOs::Other;
    };
    let navigator = window.navigator();
    let user_agent = navigator.user_agent().unwrap_or_default();
    let platform = navigator.platform().unwrap_or_default();
    if is_linux_user_agent(&user_agent, &platform) {
        HostOs::Linux
    } else {
        HostOs::Other
    }
}

pub(super) fn is_linux_user_agent(user_agent: &str, platform: &str) -> bool {
    let ua = user_agent.to_ascii_lowercase();
    let plat = platform.to_ascii_lowercase();
    if ua.contains("android")
        || ua.contains("cros")
        || ua.contains("windows")
        || ua.contains("mac os")
        || ua.contains("iphone")
        || ua.contains("ipad")
    {
        return false;
    }
    plat.starts_with("linux") || ua.contains("linux")
}

pub(super) fn adapter_has_anv_fast_clear_bug_for_host(
    info: &wgpu::AdapterInfo,
    host: HostOs,
) -> bool {
    if host != HostOs::Linux {
        return false;
    }
    match info.backend {
        wgpu::Backend::BrowserWebGpu => {
            if info.device_type == wgpu::DeviceType::Cpu {
                return false;
            }
            info.driver.eq_ignore_ascii_case("intel")
                && info.driver_info.to_ascii_lowercase().starts_with("gen-12")
        }
        wgpu::Backend::Gl => {
            let renderer = info.name.to_ascii_lowercase();
            if !renderer.contains("vulkan")
                || !renderer.contains("intel")
                || !renderer.contains("mesa")
            {
                return false;
            }
            // Chrome strips the Mesa patch version from UNMASKED_RENDERER_WEBGL
            // ("... Intel open-source Mesa driver)"); exclude only when a
            // reported version is known to be past 26.3.x.
            parse_mesa_version(&renderer).is_none_or(|ver| ver <= (26, 3))
                && is_intel_gen12_renderer(&renderer)
        }
        _ => false,
    }
}

fn parse_mesa_version(renderer: &str) -> Option<(u32, u32)> {
    let tail = renderer
        .split_once("mesa driver-")
        .or_else(|| renderer.split_once("mesa "))
        .map(|(_, rest)| rest)?;
    let digits = tail.trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut parts = digits.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor_str: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let minor: u32 = minor_str.parse().ok()?;
    Some((major, minor))
}

fn is_intel_gen12_renderer(renderer: &str) -> bool {
    const GEN12_MARKERS: &[&str] = &[
        "gen-12",
        "gen12",
        "(tgl",
        "(rkl",
        "(adl",
        "(rpl",
        "(dg1",
        "(dg2",
        "(acm",
        "iris(r) xe",
        "uhd graphics 710",
        "uhd graphics 730",
        "uhd graphics 750",
        "uhd graphics 770",
        "arc(tm) a",
    ];
    GEN12_MARKERS.iter().any(|marker| renderer.contains(marker))
}

#[cfg(test)]
#[path = "tests/web_detect_tests.rs"]
mod tests;
