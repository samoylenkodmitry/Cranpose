    const stored = key => {
        try {
            return localStorage.getItem(key);
        } catch {
            return null;
        }
    };
    const mayDrawOnWebGpu = () => {
        if (!navigator.gpu || backend === "gl" || backend === "cpu") return false;
        const found = stored("cranpose_webgpu_probe_v1");
        return /Android/.test(navigator.userAgent) ? found === `${navigator.userAgent}\nok` : found !== `${navigator.userAgent}\nnull`;
    };
    if (stored("cranpose_first_screen_webgpu") === null && mayDrawOnWebGpu()) ask("PIPELINES_FILE");
