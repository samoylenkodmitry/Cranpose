// Records the WebGPU objects of a web app's first screen with the recorder of
// Cranpose (`crates/cranpose/src/web/record_first_screen_webgpu.js`) and puts
// them beside the app's wasm. The page's snippet
// (`crates/cranpose/src/web/first_screen_webgpu.rs`) then makes them before
// the wasm runs.
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const RECORDER = "globalThis.__cranposeFirstScreenRecorder";

// The script that a recording run needs in the page before the page's own.
export const FIRST_SCREEN_WEBGPU_RECORDER =
    await readFile(new URL("../../crates/cranpose/src/web/record_first_screen_webgpu.js", import.meta.url), "utf8");

export class FirstScreenWebGpu {
    #records = [];
    #written = null;

    // Takes what the page left. A page on WebGL leaves nothing.
    async add(cdp) {
        const record = await cdp.evaluate(`${RECORDER}.recorded()`);
        if (!record) return;
        const records = [...this.#records, record];
        this.#written = await cdp.evaluate(`${RECORDER}.joined(${JSON.stringify(records)})`);
        this.#records = records;
    }

    // Writes the records into `pkgDir` and has the page's script read them.
    // Tells the size of the file, or null where no page drew on WebGPU.
    async embed(pkgDir) {
        if (!this.#written) return null;
        const { file, text, marker, replacement } = this.#written;
        const scripts = (await readdir(pkgDir, { recursive: true })).filter(name => name.endsWith(".js"));
        let patched = 0;
        for (const name of scripts) {
            const source = await readFile(join(pkgDir, name), "utf8");
            if (!source.includes(marker)) continue;
            await writeFile(join(pkgDir, name), source.replace(marker, () => replacement));
            patched += 1;
        }
        if (patched === 0) throw new Error(`no script under ${pkgDir} reads ${file}`);
        await writeFile(join(pkgDir, file), text);
        return text.length;
    }
}
