#!/usr/bin/env node
// Opens the page of crates/cranpose-services/tests/services-web and watches
// what its services ask of the browser. The page sets no service up, so each
// must find the page's own part at the first call. A service that the
// application cleared must stay away, before and after its first use.
import assert from "node:assert/strict";
import { launchChrome } from "../chrome.mjs";

const url = process.argv[2];
const output = process.argv[3];
assert.ok(url && output, "pass the URL of the services page and an output directory");

// Records the calls instead of what they would do to the person's desktop.
const SPY = `
    window.calls = [];
    window.Notification = class {
        static permission = 'granted';
        static requestPermission = async () => this.permission;
        constructor(title) { calls.push('notification ' + title); }
        close() {}
    };
    navigator.vibrate = duration => calls.push('vibrate ' + duration) > 0;
    navigator.canShare = () => true;
    navigator.share = async data => { calls.push('share ' + data.files[0].name); };
    const src = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'src');
    Object.defineProperty(HTMLMediaElement.prototype, 'src', {
        ...src,
        set(value) { calls.push('audio ' + value); src.set.call(this, value); },
    });`;
const USED = ["notification Title", "vibrate 20", "share a.txt", "audio data:audio/wav;base64,"];
const GONE = { calls: [], said: "share Err(Unsupported), media Err(Unsupported), notifies false, motion false" };

const { cdp, close } = await launchChrome(["--window-size=400,400"], output);
const open = async () => {
    await cdp.send("Page.navigate", { url });
    await cdp.until("window.services !== undefined");
};
const use = async () => {
    const said = await cdp.evaluate("services.use_services()");
    return { calls: await cdp.evaluate("calls.splice(0)"), said };
};
// The player empties its element when it goes, so the record starts anew here.
const clear = () => cdp.evaluate("services.clear_services(); void calls.splice(0)");
let failure;
try {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: SPY });
    await open();
    const first = await use();
    assert.deepEqual(first.calls, USED, `not every service reached the browser: ${first.said}`);
    assert.match(first.said, /notifies true/, "a page with the permission says that it has none");
    const expression = "window.motion = new services.Motion(); undefined";
    await cdp.send("Runtime.evaluate", { expression, userGesture: true });
    await cdp.send("DeviceOrientation.setDeviceOrientationOverride", { alpha: 30, beta: 40, gamma: 10 });
    await cdp.until("motion.reports()");
    console.log("ok   each service finds the page's own part without a setup call");

    const random = await cdp.evaluate("Array.from(services.random_bytes())");
    assert.equal(random.length, 64);
    assert.notDeepEqual(random.slice(0, 32), random.slice(32), "the browser gave the same bytes twice");
    console.log("ok   a page has random bytes from the browser");

    await clear();
    assert.deepEqual(await use(), GONE, "a service came back after it was cleared");
    await open();
    await clear();
    assert.deepEqual(await use(), GONE, "a service that was cleared before its first use came back");
    console.log("ok   a cleared service stays away, before and after its first use");

    // Safari on an iPhone shows a page with no such class.
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: "delete window.Notification;" });
    await open();
    const bare = await use();
    assert.deepEqual(bare.calls, USED.slice(1), "a page with no notifications lost another service");
    assert.match(bare.said, /notifies false/, "a page with no notifications says that it has them");
    console.log("ok   a browser with no notifications says so and keeps the other services");
} catch (error) {
    failure = error;
    console.log("FAIL " + error.message);
    for (const line of cdp.logs.slice(-40)) console.log("     " + line);
} finally {
    await close();
}
if (failure) process.exit(1);
