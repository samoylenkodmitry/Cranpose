use wasm_bindgen::{JsValue, prelude::wasm_bindgen};
use web_sys::HtmlCanvasElement;

#[wasm_bindgen(inline_js = r#"
const CSS = `[data-cranpose-startup-error]{position:fixed;inset:0;z-index:9999;display:grid;place-items:center;overflow:auto;box-sizing:border-box;padding:24px;background:#f6f7fb;color:#171821;font-family:Inter,ui-sans-serif,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}[data-cranpose-startup-error] .c{display:flex;flex-direction:column;align-items:center;width:min(28rem,100%);text-align:center}[data-cranpose-startup-error] .b{display:grid;place-items:center;width:3.5rem;height:3.5rem;margin-bottom:1.1rem;border:1px solid rgba(65,63,121,.1);border-radius:1.25rem;background:#fff;color:#bc3347;font-size:1.4rem;font-weight:750}[data-cranpose-startup-error] h1{margin:0 0 .7rem;font-size:1.1rem;font-weight:650;letter-spacing:-.01em}[data-cranpose-startup-error] p{margin:0 0 .65rem;max-width:100%;color:#4d5060;font-size:.88rem;line-height:1.5}[data-cranpose-startup-error] button{margin:.45rem 0 1rem;min-width:6.5rem;min-height:2.6rem;border:0;border-radius:.8rem;background:#27283a;color:#fff;font:inherit;font-size:.9rem;font-weight:600;cursor:pointer}[data-cranpose-startup-error] details{width:100%;text-align:left;color:#626577;font-size:.78rem}[data-cranpose-startup-error] summary{cursor:pointer;text-align:center;user-select:none}[data-cranpose-startup-error] pre{margin:.5rem 0 0;padding:.75rem;border-radius:.65rem;background:#eceef5;color:#2c2e3a;white-space:pre-wrap;overflow-wrap:anywhere;font-size:.75rem;line-height:1.45}`;
function asStatus(v) {
    if (typeof v === "string") return v;
    return "error:" + (v?.name && v?.message ? `${v.name}: ${v.message}` : v?.message || String(v));
}
function gpuReason(s) {
    if (s === "ok") return "available";
    if (s === "no-api") return "navigator.gpu is absent";
    if (s === "null") return "requestAdapter() returned no adapter";
    return s.startsWith("error:") ? s.slice(6) : s;
}
function glReason(s) {
    if (s === "ok") return "available";
    if (s === "null") return 'getContext("webgl2") returned null';
    if (s.startsWith("unavail:")) return s.slice(8);
    return s.startsWith("error:") ? s.slice(6) : s;
}
function gpuDetail(s, pref) {
    if (s === "ok") return pref === "gl" ? "WebGPU: available (skipped by ?backend=gl)" : "WebGPU: available";
    if (s === "no-api") return "WebGPU: unavailable (navigator.gpu is absent)";
    if (s === "null") return "WebGPU: unavailable (navigator.gpu.requestAdapter() returned null)";
    return `WebGPU: error (${s.startsWith("error:") ? s.slice(6) : s})`;
}
function glDetail(s, pref) {
    if (s === "ok") return pref === "webgpu" ? "WebGL2: available (skipped by ?backend=webgpu)" : "WebGL2: available";
    if (s === "null") return 'WebGL2: unavailable (canvas.getContext("webgl2") returned null)';
    if (s.startsWith("unavail:")) return `WebGL2: unavailable (${s.slice(8)})`;
    return `WebGL2: error (${s.startsWith("error:") ? s.slice(6) : s})`;
}
export function showStartupError(canvas, pref, rawWebgpu, rawWebgl2) {
    const webgpu = asStatus(rawWebgpu);
    const webgl2 = asStatus(rawWebgl2);
    const technical = `backend preference: ${pref}\n${gpuDetail(webgpu, pref)}\n${glDetail(webgl2, pref)}`;
    let summary;
    let paragraphs;
    if (pref === "webgpu" && webgl2 === "ok") {
        const lead = `WebGPU is unavailable in this browser (${gpuReason(webgpu)}), though WebGL2 is available.`;
        const action = "Reload without ?backend=webgpu to let Cranpose start on WebGL2.";
        summary = `${lead} ${action}`;
        paragraphs = [lead, action];
    } else if (pref === "gl" && webgpu === "ok") {
        const lead = `WebGL2 is unavailable in this browser (${glReason(webgl2)}), though WebGPU is available.`;
        const action = "Reload without ?backend=gl to let Cranpose start on WebGPU.";
        summary = `${lead} ${action}`;
        paragraphs = [lead, action];
    } else {
        const lead = `This browser did not provide WebGPU (${gpuReason(webgpu)}) or WebGL2 (${glReason(webgl2)}).`;
        summary = lead;
        paragraphs = [
            lead,
            'In Chrome or Edge, open Settings \u2192 System, turn on \u201cUse graphics acceleration when available\u201d and relaunch (check chrome://gpu).',
            'In Firefox, open Settings \u2192 General \u2192 Performance, clear \u201cUse recommended performance settings\u201d, check \u201cUse hardware acceleration when available\u201d and restart Firefox. In Safari, choose Safari \u2192 Settings for this Website, clear \u201cEnable Lockdown Mode\u201d and reload.',
        ];
    }
    console.error(`${summary}\n${technical}`);
    canvas.setAttribute("aria-hidden", "true");
    document.querySelector("[data-cranpose-startup-error]")?.remove();
    if (document.body) {
        if (!document.getElementById("cranpose-startup-error-style")) {
            const st = document.createElement("style");
            st.id = "cranpose-startup-error-style";
            st.textContent = CSS;
            (document.head || document.body).appendChild(st);
        }
        const el = (tag, text, cls) => {
            const node = document.createElement(tag);
            if (cls) node.className = cls;
            if (text != null) node.textContent = text;
            return node;
        };
        const main = el("main");
        main.setAttribute("data-cranpose-startup-error", "true");
        main.setAttribute("role", "alert");
        const card = el("div", null, "c");
        const badge = el("div", "!", "b");
        badge.setAttribute("aria-hidden", "true");
        card.appendChild(badge);
        card.appendChild(el("h1", "Cranpose couldn\u2019t start"));
        for (const text of paragraphs) card.appendChild(el("p", text));
        const btn = el("button", "Reload");
        btn.type = "button";
        btn.onclick = () => location.reload();
        card.appendChild(btn);
        const det = el("details");
        det.appendChild(el("summary", "Technical details"));
        det.appendChild(el("pre", technical));
        card.appendChild(det);
        main.appendChild(card);
        document.body.appendChild(main);
    }
    const err = new Error(summary);
    err.cranposeStartupError = true;
    err.technicalDetails = technical;
    return err;
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = showStartupError)]
    fn raw_show_startup_error(
        canvas: &HtmlCanvasElement,
        preference: &str,
        webgpu: &JsValue,
        webgl2: &JsValue,
    ) -> JsValue;
}

// Displays a readable page notice when neither WebGPU nor WebGL2 can run, and
// returns a structured JS error so host shells can record the error state
// without drawing a second alert.
pub(super) fn show_startup_error(
    canvas: &HtmlCanvasElement,
    preference: &str,
    webgpu: &JsValue,
    webgl2: &JsValue,
) -> JsValue {
    raw_show_startup_error(canvas, preference, webgpu, webgl2)
}
