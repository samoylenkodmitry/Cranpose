    const backend = new URLSearchParams(location.search).get("backend");
    const askForAdapter = async () => {
        const { platformVersion } = await navigator.userAgentData.getHighEntropyValues(["platformVersion"]);
        const glueRuns = !asked.has(address("MODULE_FILE"));
        if (glueRuns || !(parseInt(platformVersion) < 12)) return;
        if (localStorage.getItem("cranpose_webgpu_probe_v1") !== null) return;
        globalThis.__cranposeGpuProbePromise = navigator.gpu.requestAdapter()
            .then(adapter => (adapter ? "ok" : "null"), error => `error:${error}`)
            .then(webgpu => {
                if (webgpu !== "ok") ask("LINKS_FILE");
                return { webgpu, firstStart: true };
            });
        await globalThis.__cranposeGpuProbePromise;
    };
    if (backend === "gl" || (!navigator.gpu && backend !== "webgpu" && backend !== "cpu")) {
        ask("LINKS_FILE");
    } else if (backend !== "webgpu" && backend !== "cpu" && navigator.userAgentData?.platform === "Android") {
        asked.set("adapter");
        askForAdapter().catch(() => {}).then(() => forget("adapter"));
    }
