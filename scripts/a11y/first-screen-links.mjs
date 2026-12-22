// Browser probe of the WebGL2 programs of a page's first screen: a release
// page links them from its `first_screen_glsl.txt` while the browser still
// reads the page's WebAssembly, and the app then draws with those programs.
// The probe holds the WebAssembly back until a program linked, or for
// HOLD_MS, so what the page does first does not depend on the network.
const HOLD_MS = 5000;

export const FIRST_SCREEN_LINKS_PROBE = `(() => {
    const texts = new WeakMap();
    const ahead = new Set();
    const state = { ahead: 0, drawnWith: 0, deleted: 0, twice: [] };
    window.__firstScreenLinks = state;
    const linked = new Map();
    let appStarted = false;
    let firstLink;
    const held = Promise.race([
        new Promise(resolve => { firstLink = resolve; }),
        new Promise(resolve => setTimeout(resolve, ${HOLD_MS})),
    ]);
    for (const name of ["instantiateStreaming", "instantiate"]) {
        const orig = WebAssembly[name];
        WebAssembly[name] = async function(...args) {
            await held;
            appStarted = true;
            return orig.apply(this, args);
        };
    }
    const gl = WebGL2RenderingContext.prototype;
    const before = (name, act) => {
        const orig = gl[name];
        gl[name] = function(...args) {
            act(...args);
            return orig.apply(this, args);
        };
    };
    before("shaderSource", (shader, text) => texts.set(shader, text));
    before("attachShader", (program, shader) => texts.set(program, (texts.get(program) ?? "") + texts.get(shader)));
    before("linkProgram", program => {
        const text = texts.get(program);
        linked.set(text, (linked.get(text) ?? 0) + 1);
        if (linked.get(text) === 2) state.twice.push(text.slice(0, 200));
        if (appStarted) return;
        ahead.add(program);
        state.ahead++;
        firstLink();
    });
    before("deleteProgram", program => { if (ahead.delete(program)) state.deleted++; });
    const drawn = new Set();
    before("useProgram", program => {
        if (ahead.has(program)) drawn.add(program);
        state.drawnWith = drawn.size;
    });
})();`;

export function firstScreenLinks(cdp) {
    return cdp.evaluate("window.__firstScreenLinks");
}

// What is wrong with the links of a page the probe watched.
export function firstScreenLinkErrors({ ahead, drawnWith, deleted, twice }) {
    if (ahead === 0) return ["the page linked no program before its WebAssembly was in"];
    const errors = twice.map(text => `a program linked twice: ${text}`);
    if (drawnWith === 0) errors.push(`the app drew with none of the ${ahead} programs linked ahead of it`);
    if (deleted > 0) errors.push(`the app left ${deleted} of the ${ahead} programs linked ahead of it unused`);
    return errors;
}
