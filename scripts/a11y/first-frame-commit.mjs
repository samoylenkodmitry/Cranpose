// Shared browser probe verifying that Frame 0 drawn during startup microtasks
// is committed by the first BeginMainFrame before Frame 1 overwrites the canvas.
// Covers all three web presenters: WebGPU (drawn GPUQueue.submit), WebGL2
// (draw* on #cranpose-canvas), and CPU 2D Canvas (putImageData).
export const FIRST_FRAME_COMMIT_PROBE = `(() => {
    const state = {
        inRafDepth: 0,
        currentRafTs: null,
        commitRafTs: null,
        lastRafTs: null,
        rafTicksAfterFrame0: 0,
        frame0PresentsOutsideRaf: 0,
        presentsInCommitRaf: 0,
        presentsAfterCommitRaf: 0,
        wgpuDraws: 0,
        wgpuDrawsAtLastSubmit: 0,
    };
    window.__firstFrameCommitProbe = state;
    const recordPresent = () => {
        if (state.inRafDepth === 0) {
            state.frame0PresentsOutsideRaf += 1;
            // Reset commit tracking on each outside-rAF present so startup
            // prewarm submits before Frame 0 never latch an earlier rAF tick.
            state.commitRafTs = null;
            state.lastRafTs = null;
            state.rafTicksAfterFrame0 = 0;
            state.presentsInCommitRaf = 0;
            state.presentsAfterCommitRaf = 0;
            return;
        }
        if (state.frame0PresentsOutsideRaf === 0) return;
        if (state.currentRafTs === state.commitRafTs) {
            state.presentsInCommitRaf += 1;
        } else {
            state.presentsAfterCommitRaf += 1;
        }
    };
    const isAppCanvas = canvas => !!canvas && canvas.id === "cranpose-canvas";
    const origRaf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = function(cb) {
        return origRaf(function(ts) {
            if (state.frame0PresentsOutsideRaf > 0) {
                if (state.commitRafTs === null) {
                    state.commitRafTs = ts;
                }
                if (ts !== state.lastRafTs) {
                    state.lastRafTs = ts;
                    state.rafTicksAfterFrame0 += 1;
                }
            }
            const prevTs = state.currentRafTs;
            state.currentRafTs = ts;
            state.inRafDepth += 1;
            try {
                return cb(ts);
            } finally {
                state.inRafDepth -= 1;
                state.currentRafTs = prevTs;
            }
        });
    };
    if (typeof GPURenderPassEncoder !== "undefined") {
        for (const name of ["draw", "drawIndexed", "drawIndirect", "drawIndexedIndirect"]) {
            if (typeof GPURenderPassEncoder.prototype[name] === "function") {
                const orig = GPURenderPassEncoder.prototype[name];
                GPURenderPassEncoder.prototype[name] = function(...args) {
                    state.wgpuDraws += 1;
                    return orig.apply(this, args);
                };
            }
        }
    }
    if (typeof GPUQueue !== "undefined" && GPUQueue.prototype.submit) {
        const origSubmit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(...args) {
            if (state.wgpuDraws > state.wgpuDrawsAtLastSubmit) {
                state.wgpuDrawsAtLastSubmit = state.wgpuDraws;
                recordPresent();
            }
            return origSubmit.apply(this, args);
        };
    }
    const origPut = CanvasRenderingContext2D.prototype.putImageData;
    CanvasRenderingContext2D.prototype.putImageData = function(...args) {
        if (isAppCanvas(this.canvas)) recordPresent();
        return origPut.apply(this, args);
    };
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function(type, opts) {
        const ctx = origGetContext.call(this, type, opts);
        if (ctx && type === "webgl2" && !ctx.__firstFrameCommitHooked) {
            ctx.__firstFrameCommitHooked = true;
            for (const name of ["drawArrays", "drawElements", "drawElementsInstanced", "drawArraysInstanced"]) {
                if (typeof ctx[name] === "function") {
                    const orig = ctx[name].bind(ctx);
                    ctx[name] = function(...args) {
                        if (isAppCanvas(ctx.canvas)) recordPresent();
                        return orig(...args);
                    };
                }
            }
        }
        return ctx;
    };
})();`;

export async function waitForFirstFrameCommitStats(cdp, timeoutMs = 15_000) {
    await cdp.until(
        `window.__cranposeAppState?.phase === 'running'
         && window.__firstFrameCommitProbe
         && window.__firstFrameCommitProbe.rafTicksAfterFrame0 >= 3
         && window.__firstFrameCommitProbe.presentsAfterCommitRaf > 0`,
        timeoutMs,
    );
    return cdp.evaluate("({ ...window.__firstFrameCommitProbe })");
}

export function validateFirstFrameCommitStats(stats, label) {
    const errors = [];
    if (!stats || stats.frame0PresentsOutsideRaf <= 0) {
        errors.push(`${label}: Frame 0 did not present synchronously before the first BeginMainFrame (${JSON.stringify(stats)})`);
    }
    if (!stats || stats.presentsInCommitRaf !== 0) {
        errors.push(`${label}: Frame 1 drew ${stats?.presentsInCommitRaf} time(s) inside the first BeginMainFrame before Frame 0 committed (${JSON.stringify(stats)})`);
    }
    if (!stats || stats.presentsAfterCommitRaf <= 0) {
        errors.push(`${label}: animation did not continue presenting after Frame 0 committed (${JSON.stringify(stats)})`);
    }
    return errors;
}
