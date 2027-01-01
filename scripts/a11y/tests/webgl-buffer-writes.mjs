#!/usr/bin/env node
// `Queue::write_buffer` on WebGL hands the bytes to the browser at once, with no
// staging buffer. Verifies, on a WebGL device of the page's own, that each
// submit still finds what was written before it and nothing written after it,
// that a write over a part keeps the rest, that the rest of a new buffer reads
// as zero, that a write lands over a copy to its buffer that waited, and that
// one into a mapped or a freed buffer or past an end writes nothing and reports
// an error. WebGL refuses an index buffer at the targets of other buffers, and says
// so in the console. The writes before each other one of the first submits that draw
// are copies, because a GL driver drew a frame with what was written over its bytes.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the shared-device probe site and an output directory");

const { cdp, close } = await launchChrome(["--window-size=400,300", ...GPU_FLAGS], output);
try {
    const entry = new URL("index.html", url).href;
    await cdp.send("Page.navigate", { url: entry });
    await cdp.until(`location.href === ${JSON.stringify(entry)} && document.readyState === 'complete'`);
    const { words, calls } = await cdp.evaluate(`(async () => {
        const { prototype } = WebGL2RenderingContext;
        const letters = { bufferSubData: 'w', copyBufferSubData: 'c', drawArrays: 'd', drawArraysInstanced: 'd' };
        let calls = '';
        for (const [name, letter] of Object.entries(letters)) {
            const call = prototype[name];
            prototype[name] = function (...values) {
                calls += letter;
                return call.apply(this, values);
            };
        }
        const probe = await import('./pkg/cranpose_render_wgpu_shared_device_web.js');
        await probe.default();
        const writes = await probe.webgl_buffer_writes(document.createElement('canvas'));
        for (let words; ; await new Promise(next => setTimeout(next, 5))) {
            if ((words = writes.words())) return { words, calls };
        }
    })()`);
    writeFileSync(join(output, "report.json"), JSON.stringify({ words, calls, console: cdp.logs }, null, 2));
    const [first, second, third, fresh, waited, mapped, after, end, texture, drawn, ...refused] = words;
    assert.equal(first, "1 1 1 1", "the first submit finds the write before it and not the one after it");
    assert.equal(second, "2 2 2 2", "the second submit finds the same range written after the first");
    assert.equal(third, "2 3 2 2", "a write over a part keeps the rest");
    assert.equal(fresh, "0 4 5 0", "the rest of a new buffer is zero");
    assert.equal(waited, "6 7 6 6", "a write lands over the copy that waited before it");
    assert.equal(mapped, "9 10 9 9", "a write lands over the bytes of the creation");
    assert.equal(after, "13 13 13 13", "a write lands after a written buffer was freed");
    assert.equal(end, "0 0 0 0", "a write past the end writes nothing");
    assert.equal(texture, "31 0 0 34", "the texture preserves the two words outside the clear");
    assert.equal(drawn, "24 25 22 23", "the writes between draws land over a part and keep the rest");
    assert.equal(refused.length, 5);
    assert.equal(
        calls.slice(calls.indexOf("d")),
        "dd ccd wwd ccd wwd ccd wwd ccd wwd wwd c".replaceAll(" ", ""),
        "the writes behind a draw take turns between copies and direct ones four times, then all are direct",
    );
    assert.match(refused[0], /Queue::write_buffer[^]*unmapped/, "a write into a mapped buffer reports an error");
    assert.match(refused[1], /Queue::write_buffer[^]*destroyed/, "a write into a freed buffer reports an error");
    assert.match(refused[2], /Queue::write_buffer[^]*overrun/, "a write past the end reports an error");
    assert.match(refused[3], /CLEAR_TEXTURE/, "the device rejects a clear without its feature");
    assert.match(refused[4], /QUERY_RESOLVE_BUFFER_ALIGNMENT/, "the device checks the query offset");
    assert.deepEqual(cdp.logs.filter(line => /panicked|exception:|INVALID_/.test(line)), []);
    console.log("ok   (webgl-buffer-writes) each submit finds the bytes written before it");
} catch (error) {
    console.error(cdp.logs.join("\n"));
    throw error;
} finally {
    await close();
}
