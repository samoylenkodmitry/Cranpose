#!/usr/bin/env node
// Opens an app's page and checks that the app draws its texts. An app without a
// font runs without an error and draws its shapes alone.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { ENABLE_MIRROR } from "../cdp.mjs";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the page and an output directory");

// The least share of a text's box that its glyphs cover.
const LEAST_INK = 0.03;

// The texts as a screen reader gets them. A text without a font takes no place
// and has no element.
const TEXTS = "[...document.querySelectorAll('span[data-cranpose-node]')]";

// The share of each text's box in the picture `png` that has another color than
// most of that box.
const inkOf = png => `(async () => {
    const image = new Image();
    image.src = 'data:image/png;base64,${png}';
    await image.decode();
    const context = new OffscreenCanvas(image.width, image.height).getContext('2d');
    context.drawImage(image, 0, 0);
    return ${TEXTS}.map(element => {
        const { x, y, width, height } = element.getBoundingClientRect();
        const box = context.getImageData(x, y, Math.ceil(width), Math.ceil(height));
        const colors = new Map();
        for (const color of new Uint32Array(box.data.buffer)) colors.set(color, (colors.get(color) ?? 0) + 1);
        return { text: element.textContent, ink: 1 - Math.max(...colors.values()) / (box.width * box.height) };
    });
})()`;

const { cdp, close } = await launchChrome(["--window-size=1000,800", ...GPU_FLAGS], output);
try {
    await cdp.send("Page.navigate", { url });
    await cdp.until(ENABLE_MIRROR);
    await cdp.until(`${TEXTS}.length > 0`, 10_000).catch(() => assert.fail("the app shows no text"));
    await cdp.evaluate("new Promise(drawn => requestAnimationFrame(() => requestAnimationFrame(drawn)))");
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, "page.png"), Buffer.from(data, "base64"));
    const texts = await cdp.evaluate(inkOf(data));
    assert.deepEqual(texts.filter(({ ink }) => ink < LEAST_INK), [], "the app draws no glyphs in these texts");
    console.log(`ok   (page-text) ${texts.length} texts, the least ink ${Math.min(...texts.map(({ ink }) => ink)).toFixed(3)}`);
} catch (error) {
    console.error(cdp.logs.join("\n").slice(0, 4000));
    throw error;
} finally {
    await close();
}
