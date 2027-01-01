(() => {
    const backend = new URLSearchParams(location.search).get("backend");
    const cpuModule = CPU_FILE;
    const mayDraw = navigator.gpu || "WebGL2RenderingContext" in globalThis;
    const module = mayDraw && !(cpuModule && backend === "cpu") ? "MODULE_FILE" : cpuModule;
    if (typeof WebAssembly !== "object" || !module) return;
    const plain = fetch;
    const address = what => {
        try {
            return new URL(what.url ?? what, document.baseURI).href;
        } catch {
            return null;
        }
    };
    // A browser may keep this page longer than its server keeps the files that
    // the page names. The page read again then names those of a newer build. It
    // replaces this one, once for each build that is gone.
    let verdict = null;
    const readAgain = async () => {
        const answer = await plain(location.href, { cache: "reload" });
        const page = answer.ok ? await answer.text() : "";
        const names = ["MODULE_FILE", cpuModule].filter(Boolean);
        if (!page.includes("_bg.wasm") || names.every(name => page.includes(name))) return;
        const mark = "cranpose_replaced_MODULE_FILE";
        if (sessionStorage.getItem(mark) !== null) return;
        sessionStorage.setItem(mark, "1");
        location.reload();
        await new Promise(() => {});
    };
    const newerPage = () => (verdict ??= readAgain().catch(() => {}));
    globalThis.__cranposeNewerPage = newerPage;
    const asked = new Map();
    const ask = file => {
        const stop = new AbortController();
        const answer = plain(file, { signal: stop.signal, cache: "CACHE_MODE" }).then(answer => (answer.ok ? answer : null), () => null);
        asked.set(address(file), { answer, stop });
    };
    const askForModule = file => {
        ask(file);
        const given = asked.get(address(file));
        given.answer = given.answer.then(async answer => {
            if (!answer && !given.stop.signal.aborted) await newerPage();
            return answer;
        });
    };
    const forget = file => {
        asked.delete(file);
        if (asked.size === 0 && globalThis.fetch === early) globalThis.fetch = plain;
    };
    // The page may ask for this module after all, once no adapter and no context
    // came. The first request then ends.
    const otherwise = module === cpuModule ? null : cpuModule;
    if (otherwise) asked.set(address(otherwise), null);
    const early = (what, ...how) => {
        const file = address(what);
        if (!asked.has(file)) return plain(what, ...how);
        if (asked.get(file) === null) {
            asked.get(address(module))?.stop.abort();
            forget(address(module));
            askForModule(otherwise);
        }
        const { answer, stop } = asked.get(file);
        forget(file);
        if (how.length === 0 && !what.url) return answer.then(answer => answer ?? plain(what));
        stop.abort();
        return plain(what, ...how);
    };
    askForModule(module);
    const link = document.createElement("link");
    link.rel = "modulepreload";
    link.href = module.replace(/_bg\.wasm$/, ".js");
    link.onerror = newerPage;
    document.head.append(link);
    globalThis.fetch = early;
    if (module === cpuModule) return;
    ASK_FOR_FILES;
})();
