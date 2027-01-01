    const stored = key => {
        try {
            return localStorage.getItem(key);
        } catch {
            return null;
        }
    };
    const mayDrawOnWebGpu = async () => {
        if (!navigator.gpu || backend === "gl" || backend === "cpu") return false;
        const found = stored("cranpose_webgpu_probe_v1");
        if (found === `${navigator.userAgent}\nnull`) return false;
        if (!/Android/.test(navigator.userAgent) || found === `${navigator.userAgent}\nok`) return true;
        const system = await navigator.userAgentData?.getHighEntropyValues(["platformVersion"]);
        return parseInt(system?.platformVersion) >= 12;
    };
    // Android tells its version later. An entry among the files that
    // the script asked for keeps its `fetch` in place until then.
    if (stored("cranpose_first_screen_webgpu") === null) {
        asked.set("version");
        mayDrawOnWebGpu().then(may => { if (may) ask("PIPELINES_FILE"); }).catch(() => {}).then(() => forget("version"));
    }
