// Browser probe of the code a page runs until its first picture. A browser
// compiles a WebAssembly function at its first call, the whole of it with
// every branch, so what this counts is what a first visit waits for. The probe
// marks each function's entry as the page instantiates its module: the call
// sets the function's byte in memory past the pages the module asks for. The
// first picture is the first WebGL2 draw into the canvas itself; the count
// ends with the task that drew it.
export const FIRST_PICTURE_CODE_PROBE = `(() => {
    const state = { functions: 0, bytes: 0, drawn: false };
    window.__firstPictureCode = state;
    const read = (bytes, at) => {
        let value = 0, scale = 1, byte;
        do { byte = bytes[at++]; value += (byte & 127) * scale; scale *= 128; } while (byte & 128);
        return [value, at];
    };
    const unsigned = value => {
        const out = [];
        do { const low = value % 128; value = Math.floor(value / 128); out.push(value ? low | 128 : low); } while (value);
        return out;
    };
    const signed = value => {
        const out = [];
        for (;;) {
            const low = value & 127;
            value >>= 7;
            if ((value === 0 && !(low & 64)) || (value === -1 && low & 64)) { out.push(low); return out; }
            out.push(low | 128);
        }
    };
    const PAGE = 65536;
    let base, sizes, memory;
    const mark = source => {
        const parts = [source.subarray(0, 8)], sections = [];
        for (let at = 8; at < source.length;) {
            const [size, body] = read(source, at + 1);
            sections.push({ id: source[at], at, body, end: body + size });
            at = body + size;
        }
        const code = sections.find(section => section.id === 10);
        const extra = Math.ceil(read(source, code.body)[0] / PAGE);
        for (const { id, at, body, end } of sections) {
            if (id === 5) {
                // one memory: its flags, its first size and, when limited, its most
                const flags = source[body + 1];
                let [pages, next] = read(source, body + 2);
                base = pages * PAGE;
                const limits = [1, flags, ...unsigned(pages + extra)];
                if (flags & 1) limits.push(...unsigned(read(source, next)[0] + extra));
                parts.push(Uint8Array.from([5, ...unsigned(limits.length), ...limits]));
            } else if (id === 10) {
                let [count, next] = read(source, body);
                const bodies = [Uint8Array.from(unsigned(count))];
                sizes = new Uint32Array(count);
                for (let index = 0; index < count; index++) {
                    const [size, start] = read(source, next);
                    let [groups, instructions] = read(source, start);
                    while (groups--) {
                        instructions = read(source, instructions)[1];
                        const type = source[instructions++];
                        if (type === 0x63 || type === 0x64) instructions = read(source, instructions)[1];
                    }
                    // i32.const its byte, i32.const 1, i32.store8
                    const entry = Uint8Array.from([0x41, ...signed(base + index), 0x41, 1, 0x3a, 0, 0]);
                    next = start + size;
                    sizes[index] = size;
                    bodies.push(Uint8Array.from(unsigned(size + entry.length)), source.subarray(start, instructions), entry, source.subarray(instructions, next));
                }
                parts.push(Uint8Array.from([10, ...unsigned(bodies.reduce((sum, part) => sum + part.length, 0))]));
                for (const part of bodies) parts.push(part);
            } else {
                parts.push(source.subarray(at, end));
            }
        }
        return new Blob(parts).arrayBuffer();
    };
    const instantiate = WebAssembly.instantiate;
    WebAssembly.instantiateStreaming = async (response, imports) => {
        const marked = await mark(new Uint8Array(await (await response).arrayBuffer()));
        const made = await instantiate(marked, imports);
        memory = made.instance.exports.memory;
        return made;
    };
    const count = () => {
        const called = new Uint8Array(memory.buffer, base, sizes.length);
        for (let index = 0; index < sizes.length; index++) {
            if (called[index]) { state.functions++; state.bytes += sizes[index]; }
        }
        state.drawn = true;
    };
    const gl = WebGL2RenderingContext.prototype;
    let ends;
    for (const name of ["drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced", "blitFramebuffer"]) {
        const draw = gl[name];
        gl[name] = function(...args) {
            if (memory && !ends && this.getParameter(this.DRAW_FRAMEBUFFER_BINDING) === null) ends = Promise.resolve().then(count);
            return draw.apply(this, args);
        };
    }
})();`;

export function firstPictureCode(cdp) {
    return cdp.evaluate("window.__firstPictureCode");
}
