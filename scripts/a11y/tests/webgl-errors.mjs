#!/usr/bin/env node
// A page links the WGSL compiler of WebGL only when it calls
// `wgpu::enable_wgsl_on_gl()`. Verifies, on a WebGL device of the page's own,
// that WGSL before the call gets an error with the shader's label and the name
// of the function, that the same WGSL builds after it, and that the pictures of
// a video and of an external frame need no call.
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
    const [before, after, pictures] = await cdp.evaluate(`(async () => {
        const probe = await import('./pkg/cranpose_render_wgpu_shared_device_web.js');
        await probe.default();
        return probe.errors_of_wgsl_on_webgl(document.createElement('canvas'));
    })()`);
    writeFileSync(join(output, "report.json"), JSON.stringify({ before, after, pictures, console: cdp.logs }, null, 2));
    assert.match(before, /label = 'before the call'/, "the error names the shader");
    assert.match(before, /wgpu::enable_wgsl_on_gl\(\)/, "the error names the function");
    assert.equal(after, "", "the WGSL builds after the call");
    assert.equal(pictures, "", "the shaders of the pictures build before the call");
    assert.deepEqual(cdp.logs.filter(line => /panicked|exception:/.test(line)), []);
    console.log("ok   (webgl-errors) the error names the shader and the function, and the call makes the WGSL build");
} catch (error) {
    console.error(cdp.logs.join("\n"));
    throw error;
} finally {
    await close();
}
