if (typeof WebAssembly === "object" && (navigator.gpu || self.WebGL2RenderingContext)) {
    const plain = fetch;
    const address = what => {
        try {
            return new URL(what.url ?? what, document.baseURI).href;
        } catch {
            return null;
        }
    };
    const asked = new Map();
    const ask = file => {
        const stop = new AbortController();
        const answer = plain(file, { signal: stop.signal }).then(answer => (answer.ok ? answer : null), () => null);
        asked.set(address(file), { answer, stop });
    };
    const forget = file => {
        asked.delete(file);
        if (asked.size === 0 && globalThis.fetch === early) globalThis.fetch = plain;
    };
    const early = (what, ...how) => {
        const file = address(what);
        const given = asked.get(file);
        if (!given) return plain(what, ...how);
        forget(file);
        if (how.length === 0 && !what.url) return given.answer.then(answer => answer ?? plain(what));
        given.stop.abort();
        return plain(what, ...how);
    };
    ask("MODULE_FILE");
    const link = document.createElement("link");
    link.rel = "modulepreload";
    link.href = "SCRIPT_FILE";
    document.head.append(link);
    globalThis.fetch = early;
    ASK_FOR_FILES;
}
