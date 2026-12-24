if (typeof WebAssembly === "object" && (navigator.gpu || self.WebGL2RenderingContext)) {
    const plain = fetch;
    const file = new URL("MODULE_FILE", document.baseURI).href;
    const stop = new AbortController();
    const asked = plain(file, { signal: stop.signal }).then(answer => (answer.ok ? answer : null), () => null);
    const link = document.createElement("link");
    link.rel = "modulepreload";
    link.href = "SCRIPT_FILE";
    document.head.append(link);
    const asksFor = what => {
        try {
            return new URL(what.url ?? what, document.baseURI).href === file;
        } catch {
            return false;
        }
    };
    let given = false;
    const early = (what, ...how) => {
        if (given || !asksFor(what)) return plain(what, ...how);
        given = true;
        if (globalThis.fetch === early) globalThis.fetch = plain;
        if (how.length === 0 && !what.url) return asked.then(answer => answer ?? plain(what));
        stop.abort();
        return plain(what, ...how);
    };
    globalThis.fetch = early;
}
