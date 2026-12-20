#!/usr/bin/env node
// Verifies `launchChrome`'s process and profile lifecycle under normal close,
// SIGTERM (as CI cancel or a web_robot timeout sends), SIGKILL (which relies
// on --remote-debugging-pipe), and stale-profile sweeping for dead owners.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { launchChrome, sweepStaleProfiles, waitForProfileTreeExit } from "../chrome.mjs";

const EXIT_SECONDS = 10;

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));

function alive(pid) {
    try {
        process.kill(pid, 0);
        return true;
    } catch (error) {
        return error.code === "EPERM";
    }
}

async function spawnChild(mode) {
    const child = spawn(process.execPath, [fileURLToPath(import.meta.url), mode],
        { stdio: ["ignore", "pipe", "inherit"] });
    let printed = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", text => { printed += text; });
    while (!printed.includes("\n")) {
        if (child.exitCode !== null) throw new Error(`the child exited with ${child.exitCode} before Chrome started`);
        await pause(100);
    }
    const line = printed.slice(0, printed.indexOf("\n")).trim();
    const { pid, profile } = JSON.parse(line);
    return { child, pid, profile };
}

if (process.argv[2] === "hold") {
    const { pid, profile } = await launchChrome([]);
    console.log(JSON.stringify({ pid, profile }));
    setInterval(() => {}, 1000);
} else if (process.argv[2] === "close-clean") {
    const { cdp, close, pid, profile } = await launchChrome([]);
    await cdp.evaluate("1 + 1");
    console.log(JSON.stringify({ pid, profile }));
    await close();
} else {
    // 1. Normal close removes the profile completely, with no helper recreating files.
    {
        const { child, pid, profile } = await spawnChild("close-clean");
        const [code] = await once(child, "exit");
        assert.equal(code, 0, `close-clean child exited with ${code}`);
        await pause(400);
        assert.equal(alive(pid), false, "Chrome exited after close()");
        assert.equal(existsSync(profile), false, `close() left profile ${profile} behind`);
        console.log("ok   close() exits Chrome and removes its profile");
    }

    // 2. SIGTERM (timeout / CI cancel) stops Chrome and removes its profile.
    {
        const { child, pid, profile } = await spawnChild("hold");
        assert.ok(alive(pid), "Chrome runs once launchChrome returns");
        assert.ok(existsSync(profile), "profile exists while Chrome runs");
        const exited = once(child, "exit");
        child.kill("SIGTERM");
        await exited;
        assert.equal(await waitForProfileTreeExit(pid, profile, EXIT_SECONDS * 1000), true,
            `Chrome ${pid} still ran ${EXIT_SECONDS} s after its script got SIGTERM`);
        await pause(300);
        assert.equal(existsSync(profile), false, `SIGTERM left profile ${profile} behind`);
        console.log("ok   SIGTERM exits Chrome and removes its profile");
    }

    // 3. SIGKILL still stops Chrome via --remote-debugging-pipe, and sweeping
    //    dead profiles removes it while sparing a live owner's profile.
    {
        const { child, pid, profile } = await spawnChild("hold");
        assert.ok(alive(pid), "Chrome runs once launchChrome returns");
        const exited = once(child, "exit");
        child.kill("SIGKILL");
        await exited;
        const deadline = Date.now() + EXIT_SECONDS * 1000;
        while (alive(pid) && Date.now() < deadline) await pause(100);
        if (alive(pid)) {
            process.kill(pid, "SIGKILL");
            assert.fail(`Chrome ${pid} still ran ${EXIT_SECONDS} s after its script got SIGKILL`);
        }
        await waitForProfileTreeExit(pid, profile, EXIT_SECONDS * 1000);
        const liveDir = mkdtempSync(join(tmpdir(), "a11y-chrome-live-test-"));
        try {
            writeFileSync(join(liveDir, ".a11y-owner.pid"), `${process.pid}\n`);
            const deadDir = mkdtempSync(join(tmpdir(), "a11y-chrome-dead-test-"));
            mkdirSync(join(deadDir, "Default"), { recursive: true });
            writeFileSync(join(deadDir, ".a11y-owner.pid"), "99999999\n");
            sweepStaleProfiles("a11y-chrome-");
            assert.equal(existsSync(profile), false, `sweepStaleProfiles left SIGKILL profile ${profile} behind`);
            assert.equal(existsSync(deadDir), false, `sweepStaleProfiles left dead profile ${deadDir} behind`);
            assert.equal(existsSync(liveDir), true, "sweepStaleProfiles must keep a live owner's profile");
        } finally {
            rmSync(liveDir, { recursive: true, force: true });
            rmSync(profile, { recursive: true, force: true });
        }
        console.log("ok   Chrome exits when its script gets SIGKILL and dead profiles are swept");
    }
}
