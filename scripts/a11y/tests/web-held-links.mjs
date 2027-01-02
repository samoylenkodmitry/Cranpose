#!/usr/bin/env node
// Opens the page of crates/cranpose/tests/effects-web on a WebGL whose programs
// hold the browser's GPU process while they compile, as in Chrome without
// KHR_parallel_shader_compile: at their link, as on a phone, or at the first draw
// with them, as with Mesa on Linux. A call that asks the GPU process for an
// answer waits until the compiles sent before it are done, and a fence signals
// then. Once the first frame is drawn, no call of the page may wait for a
// compile: such a page answers no input. The page must still come to the picture that it draws with
// links in the background, so no stand-in may stay. A layer that rests draws
// from its kept copy after some frames, which moves a channel by 1 at most.
//
// A click on the first glass of the page opens a screen that loads: some of its
// glasses come some frames after the others, and a row is gone before its
// programs are built. Few programs draw them all until each has its
// own, so the screen comes to its whole picture after few programs of glasses.
// The next start of the page knows all of them and builds no program in their
// place. So does a start that opens on that screen at once, although it reads what
// it knows after its first frame and is busy meanwhile. The clock of the compiles
// stands still on that screen. This check moves it from one program to the next and
// takes a picture after each, so the count is the same on a slow machine.
//
// A page whose scene moves in every frame builds a program after 60 frames each.
// It takes one that its document linked before the app started much sooner, and
// still lets the frames pass before a program that the document did not link.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { GPU_FLAGS, launchChrome } from "../chrome.mjs";

const [url, output] = process.argv.slice(2);
assert.ok(url && output, "pass the URL of the effects page and an output directory");

// How long the GPU process takes for a program.
const COMPILE_MS = 40;
// The page links this many programs after its first frame at least: with fewer
// this check would tell nothing.
const LINKS_BEHIND_FIRST_FRAME = 10;
const LATER_SCREEN = "index.html?glass-first";
const LATER_SCREEN_IN_FRAME_LOOP = "index.html?glass-first-in-frame-loop";
const LATER_SCREEN_AT_ONCE = "index.html?later-screen";
const IN_MOTION = "index.html?in-motion";
// The frames of a moving scene that a program waits for a still one.
const MOVING_FRAMES = 60;
// The page in motion links this many programs behind its first frame at least.
const LINKS_IN_MOTION = 4;
// The screen is whole after this many programs of glasses at most.
const GLASSES_BEFORE_WHOLE_SCREEN = 5;
// A program that draws several glasses holds this much code at most, against the
// largest program of one glass.
const SHARED_GROWTH = 1.05;
const ANSWERS = [
    "getProgramParameter", "getShaderParameter", "getProgramInfoLog", "getUniformBlockIndex", "getUniformLocation",
    "getError", "readPixels", "getBufferSubData", "checkFramebufferStatus", "clientWaitSync",
];
const PAGE_SETUP = `
    Object.defineProperty(Navigator.prototype, "gpu", { get() { return undefined; } });
    window.links = {
        framesDrawn: 0, sent: 0, sentInFirstFrame: 0, read: 0, glasses: 0, glassCodes: [], waits: [],
        // The stages of each program, and those of each link read behind the first
        // frame with the frame that read it.
        stages: [], landed: [],
        // When each program is compiled, on the clock that a check stopped, if it did.
        compiled: [], stoppedAt: undefined,
    };
    const ask = window.requestAnimationFrame;
    window.requestAnimationFrame = callback => ask.call(window, time => {
        callback(time);
        if (links.framesDrawn++ === 0) links.sentInFirstFrame = links.sent;
    });
    const gl = WebGL2RenderingContext.prototype;
    const { linkProgram, getProgramParameter } = gl;
    const glasses = new Set(), stagesOf = new Map();
    gl.linkProgram = function (program) {
        links.sent++;
        const sources = this.getAttachedShaders(program).map(shader => this.getShaderSource(shader));
        stagesOf.set(program, links.stages.push(sources) - 1);
        const glass = sources.find(source => source.includes("CP_GLASS"));
        if (glass) {
            glasses.add(program);
            links.glassCodes.push(glass.length);
        }
        return linkProgram.call(this, program);
    };
    gl.getProgramParameter = function (program, name) {
        if (name === gl.LINK_STATUS) {
            links.read++;
            if (links.framesDrawn > 0) links.landed.push({ program: stagesOf.get(program), frame: links.framesDrawn });
            links.glasses += Number(glasses.delete(program));
        }
        return getProgramParameter.call(this, program, name);
    };
`;
const DRAWS = ["drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced"];
const compilesAt = when => `
    const { getExtension, getSupportedExtensions, fenceSync, getSyncParameter } = gl;
    const parallel = "KHR_parallel_shader_compile";
    gl.getExtension = function (name) { return name === parallel ? null : getExtension.call(this, name); };
    gl.getSupportedExtensions = function () {
        return getSupportedExtensions.call(this).filter(name => name !== parallel);
    };
    let compiled = 0, used;
    const uncompiled = new Set(), now = () => links.stoppedAt ?? performance.now();
    const compile = program => {
        if (!uncompiled.delete(program)) return;
        compiled = Math.max(now(), compiled) + ${COMPILE_MS};
        links.compiled.push(compiled);
    };
    const { linkProgram: link, useProgram } = gl;
    gl.linkProgram = function (program) {
        uncompiled.add(program);
        if (${when === "link"}) compile(program);
        return link.call(this, program);
    };
    gl.useProgram = function (program) { used = program; return useProgram.call(this, program); };
    for (const name of ${JSON.stringify(DRAWS)}) {
        const draw = gl[name];
        gl[name] = function (...values) { compile(used); return draw.apply(this, values); };
    }
    for (const name of ${JSON.stringify(ANSWERS)}) {
        const answer = gl[name];
        gl[name] = function (...values) {
            const wait = compiled - now();
            if (wait > 0) {
                if (links.framesDrawn > 0) links.waits.push({ name, milliseconds: wait, glasses: glasses.size });
                if (links.stoppedAt === undefined) while (performance.now() < compiled);
                else links.stoppedAt = compiled;
            }
            return answer.apply(this, values);
        };
    }
    const behind = new WeakMap();
    gl.fenceSync = function (...values) {
        const fence = fenceSync.apply(this, values);
        behind.set(fence, compiled);
        return fence;
    };
    gl.getSyncParameter = function (fence, name) {
        const signaled = now() >= behind.get(fence);
        return name === gl.SYNC_STATUS && !signaled ? gl.UNSIGNALED : getSyncParameter.call(this, fence, name);
    };
`;
// Keeps the page busy, as a slow phone is at its start, for longer than it waits
// for its database.
const BUSY_WHILE_READING = `
    const { open } = IDBFactory.prototype;
    IDBFactory.prototype.open = function (...values) {
        const request = open.apply(this, values), end = performance.now() + 500;
        setTimeout(() => { while (performance.now() < end); });
        return request;
    };
`;
const wait = milliseconds => new Promise(done => setTimeout(done, milliseconds));

// The largest difference of a channel between two pictures.
const difference = (cdp, ...pictures) => cdp.evaluate(`(async () => {
    const [one, other] = await Promise.all(${JSON.stringify(pictures)}.map(async data => {
        const image = await createImageBitmap(await (await fetch("data:image/png;base64," + data)).blob());
        const canvas = new OffscreenCanvas(image.width, image.height).getContext("2d");
        canvas.drawImage(image, 0, 0);
        return canvas.getImageData(0, 0, image.width, image.height).data;
    }));
    return one.length === other.length ? one.reduce((most, value, at) => Math.max(most, Math.abs(value - other[at])), 0) : 255;
})()`);

async function start(cdp, address) {
    await cdp.send("Page.navigate", { url: new URL(address, url).href });
    await cdp.until("window.links?.framesDrawn > 0 && window.effects !== undefined");
}

// Opens the page at `address` after `setup` and hands back what `look` reads from it.
async function open(address, setup, look) {
    const { cdp, close } = await launchChrome(["--window-size=400,800", ...GPU_FLAGS], output);
    try {
        await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PAGE_SETUP + setup });
        await start(cdp, address);
        const seen = await look(cdp);
        assert.deepEqual(cdp.logs.filter(line => /error|panicked|exception|fell back/i.test(line)), []);
        return seen;
    } finally {
        await close();
    }
}

// What the page noted once it read every link it sent and sends no more.
async function settled(cdp) {
    let noted = {}, before;
    do {
        before = noted.sent;
        await wait(1000);
        noted = await cdp.evaluate("links");
    } while (noted.sent !== before || noted.read < noted.sent);
    return noted;
}

async function picture(cdp, name) {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(output, name), Buffer.from(data, "base64"));
    return data;
}

// The page's picture at rest, with what it noted and the picture's distance from
// `whole`.
const atRest = (name, whole) => async cdp => {
    const noted = await settled(cdp), data = await picture(cdp, name);
    return { ...noted, data, apart: whole && await difference(cdp, data, whole) };
};

const whole = await open("index.html", "", atRest("whole.png"));
for (const when of ["link", "draw"]) {
    for (const [name, address] of [["still", "index.html"], ["frame-loop", "index.html?frame-loop"]]) {
        const held = await open(address, compilesAt(when), atRest(`${name}-${when}.png`, whole.data));
        const behind = held.sent - held.sentInFirstFrame, page = `${name}, compiles at the ${when}`;
        assert.ok(behind >= LINKS_BEHIND_FIRST_FRAME, `${page}: ${behind} links after the first frame`);
        assert.deepEqual(held.waits, [], `${page}: the page waits for compiles after its first frame`);
        assert.ok(held.apart <= 1, `${page}: the page rests on another picture, ${held.apart} apart, see ${output}`);
        console.log(`ok   (web-held-links) ${page}: no wait for ${behind} programs after the first frame`);
    }
}

// Moves the stopped clock to the end of the next compile and hands back whether
// there was one: the page may send a program some frames after another. The page
// then reads the link and draws with the program.
const nextCompiled = cdp => cdp.evaluate(`(async () => {
    const frame = () => new Promise(done => requestAnimationFrame(done));
    const next = () => links.compiled.find(end => end > links.stoppedAt);
    for (const from = performance.now(); next() === undefined; await frame()) {
        if (performance.now() - from > 1000) return false;
    }
    links.stoppedAt = next();
    const landed = links.compiled.filter(end => end <= links.stoppedAt).length;
    while (links.read < landed) await frame();
    for (let left = 3; left > 0; left--) await frame();
    return true;
})()`);

// Clicks for the later screen and hands back after how many programs of glasses
// it was whole, with what the page noted from its start until it came to rest.
async function laterScreen(cdp, name) {
    const { glasses: before } = await cdp.evaluate("links.stoppedAt = performance.now(), links"), shots = [];
    for (const type of ["mousePressed", "mouseReleased"]) {
        await cdp.send("Input.dispatchMouseEvent", { type, x: 90, y: 45, button: "left", clickCount: 1 });
    }
    do {
        const { glasses } = await cdp.evaluate("links"), data = await picture(cdp, `${name}.png`);
        if (data !== shots.at(-1)?.data) shots.push({ data, glasses: glasses - before });
    } while (await nextCompiled(cdp));
    const noted = await cdp.evaluate("links");
    let first = shots.length - 1;
    while (first > 0 && await difference(cdp, shots[first - 1].data, shots.at(-1).data) <= 1) first--;
    writeFileSync(join(output, `${name}-first-whole.png`), Buffer.from(shots[first].data, "base64"));
    assert.deepEqual(noted.waits.filter(wait => wait.glasses > 0), [], `${name}: the page waits for a glass`);
    return { ...noted, whole: shots[first].glasses, data: shots.at(-1).data };
}

const laterWhole = await open(LATER_SCREEN, compilesAt("link"), async cdp => {
    await settled(cdp);
    const first = await laterScreen(cdp, "later-screen");
    assert.ok(first.whole <= GLASSES_BEFORE_WHOLE_SCREEN, `the later screen is whole after ${first.whole} programs of glasses`);
    console.log(`ok   (web-held-links) a later screen: whole after ${first.whole} of ${first.glasses} programs of glasses`);
    // The page knows the programs of both screens once it kept them, so its next
    // start builds no program that draws in place of them.
    await cdp.until('Object.keys(localStorage).some(key => key.startsWith("cranpose_gpu_cache"))');
    await start(cdp, LATER_SCREEN);
    await settled(cdp);
    const second = await laterScreen(cdp, "second-start");
    assert.ok(second.glasses < first.glasses, `the second start builds ${second.glasses} programs of glasses, the first ${first.glasses}`);
    // A frame waits as long as one program takes.
    const [shared, own] = [first, second].map(({ glassCodes }) => Math.max(...glassCodes));
    assert.ok(shared <= own * SHARED_GROWTH, `a program of several glasses holds ${shared} bytes, the largest of one ${own}`);
    console.log(`ok   (web-held-links) the second start: ${second.glasses} programs of glasses, the largest of ${own} bytes in place of ${shared}`);
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: BUSY_WHILE_READING });
    await start(cdp, LATER_SCREEN_AT_ONCE);
    const { glassCodes } = await settled(cdp), unknown = glassCodes.filter(code => !second.glassCodes.includes(code));
    assert.ok(glassCodes.length > 1, "a start on the later screen builds programs of glasses");
    assert.deepEqual(unknown, [], "a start on the later screen builds a program of several glasses that it knows");
    console.log(`ok   (web-held-links) a start on the later screen: ${glassCodes.length} programs of glasses, each known`);
    return first.data;
});
await open(LATER_SCREEN_IN_FRAME_LOOP, compilesAt("link"), async cdp => {
    await settled(cdp);
    const { data } = await laterScreen(cdp, "frame-loop-later-screen"), apart = await difference(cdp, data, laterWhole);
    assert.ok(apart <= 1, `the later screen of a frame loop rests on another picture, ${apart} apart, see ${output}`);
    console.log("ok   (web-held-links) a later screen in a frame loop: the same picture");
});

// Links each program of `stages` as the page's canvas gets its context, as the
// document of a recorded page does, and keeps them for the app.
const linkAhead = stages => `
    const { getContext } = HTMLCanvasElement.prototype;
    HTMLCanvasElement.prototype.getContext = function (...values) {
        const context = getContext.apply(this, values);
        if (!context || values[0] !== "webgl2" || this.id !== "app" || context.linkedPrograms) return context;
        context.linkedPrograms = new Map(${JSON.stringify(stages)}.map(sources => {
            const program = context.createProgram();
            sources.forEach((source, at) => {
                const shader = context.createShader(at === 0 ? context.VERTEX_SHADER : context.FRAGMENT_SHADER);
                context.shaderSource(shader, source);
                context.compileShader(shader);
                context.attachShader(program, shader);
            });
            context.linkProgram(program);
            return [sources.join(""), program];
        }));
        return context;
    };
`;
// What the page in motion noted once it links no more programs. One waits for more
// frames than `settled` watches.
async function inMotion(setup) {
    return open(IN_MOTION, compilesAt("link") + setup, async cdp => {
        for (let noted, before = -1; ; before = noted.sent) {
            const { framesDrawn } = await cdp.evaluate("links");
            await cdp.until(`links.framesDrawn > ${framesDrawn + 2 * MOVING_FRAMES} && links.read === links.sent`, 60_000);
            noted = await cdp.evaluate("links");
            if (noted.sent === before) return noted;
        }
    });
}
const frameOf = ({ stages, landed }, wanted) =>
    landed.find(({ program }) => stages[program].join("") === wanted.join(""))?.frame;
const late = await inMotion(""), behind = late.stages.slice(late.sentInFirstFrame);
assert.ok(behind.length >= LINKS_IN_MOTION, `${behind.length} links behind the first frame of a page in motion, ${late.sent} in all`);
const lateFrames = behind.map(stages => frameOf(late, stages));
assert.ok(lateFrames.at(-1) > 2 * MOVING_FRAMES, `a page in motion links ${behind.length} programs in ${lateFrames.at(-1)} frames`);
const known = behind.slice(0, -1), ahead = await inMotion(linkAhead(known));
const aheadFrames = known.map(stages => frameOf(ahead, stages)), unknownFrame = frameOf(ahead, behind.at(-1));
// A busy host lands them some frames later, so they are held against the
// programs of the run above and not against a count of frames.
assert.ok(Math.max(...aheadFrames) * 5 < lateFrames.at(-2), `programs linked ahead land in the frames ${aheadFrames}, the others in ${lateFrames}`);
assert.ok(unknownFrame - Math.max(...aheadFrames) >= MOVING_FRAMES, `a program that no document linked lands in frame ${unknownFrame}`);
console.log(`ok   (web-held-links) in motion: programs linked ahead land in the frames ${aheadFrames} in place of ${lateFrames.slice(0, -1)}, one that is not in ${unknownFrame}`);
