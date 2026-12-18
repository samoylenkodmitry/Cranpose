use super::{HostOs, adapter_has_anv_fast_clear_bug_for_host, is_linux_user_agent};

fn webgpu_info(vendor: &str, arch: &str, device_type: wgpu::DeviceType) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: String::new(),
        vendor: 0,
        device: 0,
        device_type,
        device_pci_bus_id: String::new(),
        driver: vendor.to_owned(),
        driver_info: arch.to_owned(),
        backend: wgpu::Backend::BrowserWebGpu,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: None,
        limit_bucket: None,
    }
}

fn gl_info(renderer: &str) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: renderer.to_owned(),
        vendor: 0,
        device: 0,
        device_type: wgpu::DeviceType::IntegratedGpu,
        device_pci_bus_id: String::new(),
        driver: String::new(),
        driver_info: String::new(),
        backend: wgpu::Backend::Gl,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: None,
        limit_bucket: None,
    }
}

#[test]
fn linux_user_agent_excludes_mobile_and_other_desktops() {
    assert!(is_linux_user_agent(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/158.0.0.0",
        "Linux x86_64"
    ));
    assert!(!is_linux_user_agent(
        "Mozilla/5.0 (Linux; Android 15; Pixel 8) Chrome/158.0.0.0",
        "Linux armv8l"
    ));
    assert!(!is_linux_user_agent(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/158.0.0.0",
        "Win32"
    ));
    assert!(!is_linux_user_agent(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/158.0.0.0",
        "MacIntel"
    ));
    assert!(!is_linux_user_agent(
        "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) Chrome/158.0.0.0",
        "Linux x86_64"
    ));
}

#[test]
fn webgpu_matches_only_linux_intel_gen12_hardware() {
    let gen12lp = webgpu_info("intel", "gen-12lp", wgpu::DeviceType::Other);
    assert!(adapter_has_anv_fast_clear_bug_for_host(
        &gen12lp,
        HostOs::Linux
    ));
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &gen12lp,
        HostOs::Other
    ));

    let gen12hp = webgpu_info("Intel", "gen-12hp", wgpu::DeviceType::Other);
    assert!(adapter_has_anv_fast_clear_bug_for_host(
        &gen12hp,
        HostOs::Linux
    ));

    let fallback = webgpu_info("intel", "gen-12lp", wgpu::DeviceType::Cpu);
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &fallback,
        HostOs::Linux
    ));

    let xe2 = webgpu_info("intel", "xe-2lpg", wgpu::DeviceType::Other);
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &xe2,
        HostOs::Linux
    ));

    let amd = webgpu_info("amd", "rdna-3", wgpu::DeviceType::Other);
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &amd,
        HostOs::Linux
    ));

    let swiftshader = webgpu_info("google", "swiftshader", wgpu::DeviceType::Cpu);
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &swiftshader,
        HostOs::Linux
    ));
}

#[test]
fn webgl_matches_only_linux_intel_gen12_vulkan_mesa_through_26_3() {
    let adl_26_3 = gl_info(
        "ANGLE (Intel, Vulkan 1.4.363 (Intel(R) UHD Graphics 730 (ADL-S GT1) (0x00004692)), Intel open-source Mesa driver-26.3.1)",
    );
    assert!(adapter_has_anv_fast_clear_bug_for_host(
        &adl_26_3,
        HostOs::Linux
    ));
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &adl_26_3,
        HostOs::Other
    ));

    let adl_chrome_unversioned = gl_info(
        "ANGLE (Intel, Vulkan 1.4.363 (Intel(R) UHD Graphics 730 (ADL-S GT1) (0x00004692)), Intel open-source Mesa driver)",
    );
    assert!(adapter_has_anv_fast_clear_bug_for_host(
        &adl_chrome_unversioned,
        HostOs::Linux
    ));
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &adl_chrome_unversioned,
        HostOs::Other
    ));

    let tgl_25_2 = gl_info(
        "ANGLE (Intel, Vulkan 1.4.311 (Intel(R) Xe Graphics (TGL GT2) (0x00009a49)), Intel open-source Mesa driver-25.2.4)",
    );
    assert!(adapter_has_anv_fast_clear_bug_for_host(
        &tgl_25_2,
        HostOs::Linux
    ));

    let adl_26_4 = gl_info(
        "ANGLE (Intel, Vulkan 1.4.363 (Intel(R) UHD Graphics 730 (ADL-S GT1) (0x00004692)), Intel open-source Mesa driver-26.4.0)",
    );
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &adl_26_4,
        HostOs::Linux
    ));

    let iris_gl = gl_info(
        "ANGLE (Intel, Mesa Intel(R) UHD Graphics 730 (ADL-S GT1), OpenGL ES 3.2 Mesa 26.3.1)",
    );
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &iris_gl,
        HostOs::Linux
    ));

    let gen9_skl = gl_info(
        "ANGLE (Intel, Vulkan 1.4.311 (Intel(R) HD Graphics 530 (SKL GT2) (0x00001912)), Intel open-source Mesa driver-26.3.1)",
    );
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &gen9_skl,
        HostOs::Linux
    ));

    let swiftshader = gl_info(
        "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver-5.0.0)",
    );
    assert!(!adapter_has_anv_fast_clear_bug_for_host(
        &swiftshader,
        HostOs::Linux
    ));
}
