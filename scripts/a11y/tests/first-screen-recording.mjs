#!/usr/bin/env node
// Checks what a build does when headless Chrome fails to record a page's first
// screen: it tries again, and with no recording at all a build on CI ends with
// an error, where one by hand goes on with a warning.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromePath } from "../chrome.mjs";

const REPO = fileURLToPath(new URL("../../..", import.meta.url));
const PAGE = `<!DOCTYPE html><meta name="viewport" content="width=device-width"><script>
globalThis.__cranposeFirstScreenPipelines = new TextEncoder().encode(innerWidth + "@" + devicePixelRatio + location.search + ";");
</script>`;

const stage = mkdtempSync(join(tmpdir(), "first-screen-recording-"));

function program(name, body) {
    const path = join(stage, name);
    writeFileSync(path, `#!/usr/bin/env bash\n${body}\n`);
    chmodSync(path, 0o755);
    return path;
}

function run(command, args, env) {
    const { CI, CRANPOSE_WEB_RECORD_FIRST_SCREEN, ...own } = process.env;
    const { status, stdout, stderr } = spawnSync(command, args, { env: { ...own, ...env }, encoding: "utf8" });
    return { status, printed: stdout + stderr };
}

try {
    const [site, recorded, pkg] = ["site", "recorded", "pkg"].map(name => join(stage, name));
    for (const dir of [site, recorded, pkg]) mkdirSync(dir);
    writeFileSync(join(site, "index.html"), PAGE);
    writeFileSync(join(site, "app.wasm"), "");

    // Chrome fails at its first two starts.
    const starts = join(stage, "starts");
    const flaky = program("flaky-chrome", `echo start >> ${starts}
[ "$(wc -l < ${starts})" -gt 2 ] || exit 1
exec ${JSON.stringify(chromePath())} "$@"`);
    const again = run(process.execPath, [join(REPO, "scripts/web/record_first_screen.mjs"), site, "index.html", recorded], { CHROME: flaky });
    assert.equal(again.status, 0, again.printed);
    assert.equal(
        readFileSync(join(recorded, "first_screen_pipelines.bin"), "utf8"),
        "412@2.625?backend=gl;412@2.625;1280@2?backend=gl;1280@2;1366@1.5?backend=gl;1366@1.5;",
        "each viewport and backend is recorded once",
    );
    console.log("ok   a recording starts Chrome again after a failure");

    const cargo = join(stage, "tools");
    mkdirSync(cargo);
    program("tools/cargo", "exit 0");
    const without = { CHROME: program("no-chrome", "exit 1"), PATH: `${cargo}:${process.env.PATH}` };
    const steps = {
        "record_and_rebuild_first_screen.sh": [REPO, site, "index.html", recorded, pkg],
        "move_unrun_branches.sh": [REPO, site, "index.html", recorded, join(site, "app.wasm")],
    };
    for (const [step, args] of Object.entries(steps)) {
        const script = join(REPO, "scripts/web", step);
        const local = run(script, args, without);
        assert.equal(local.status, 0, `${step} by hand ended with ${local.status}: ${local.printed}`);
        assert.match(local.printed, /Warning: recording the first screen/, local.printed);
        for (const env of [{ CI: "true" }, { CRANPOSE_WEB_RECORD_FIRST_SCREEN: "required" }]) {
            const release = run(script, args, { ...without, ...env });
            assert.notEqual(release.status, 0, `${step} with ${JSON.stringify(env)} went on without a recording: ${release.printed}`);
            assert.match(release.printed, /error: recording the first screen/, release.printed);
        }
        console.log(`ok   ${step} without a recording ends a build on CI and warns in one by hand`);
    }
} finally {
    rmSync(stage, { recursive: true, force: true });
}
