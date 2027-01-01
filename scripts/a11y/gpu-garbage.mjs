// Browser probe of the GPU memory that a page drops. A browser keeps the memory
// of a dropped buffer or texture until it collects garbage, which can take
// minutes, so a page destroys what it drops. The probe finds the ones that
// waited for the collection.
const LEAST_BYTES = 64 * 1024;

export const GPU_GARBAGE_PROBE = `(() => {
    if (typeof GPUDevice === "undefined") return;
    const made = [];
    window.__gpuGarbage = () => made.filter(it => !it.destroyed && !it.object.deref()).map(it => it.name);
    // A texel holds one byte at least.
    const texels = ({ width, height = 1, depthOrArrayLayers = 1, ...size }) =>
        width === undefined ? Object.values(size).reduce((all, side) => all * side, 1) : width * height * depthOrArrayLayers;
    const watch = (create, bytes) => {
        const own = GPUDevice.prototype[create];
        GPUDevice.prototype[create] = function(descriptor) {
            const object = own.call(this, descriptor);
            const size = bytes(descriptor);
            if (size >= ${LEAST_BYTES}) {
                const it = { name: descriptor.label + " of " + size + (create === "createBuffer" ? " bytes" : " texels"), object: new WeakRef(object), destroyed: false };
                made.push(it);
                object.destroy = function() { it.destroyed = true; delete this.destroy; this.destroy(); };
            }
            return object;
        };
    };
    watch("createBuffer", descriptor => descriptor.size);
    watch("createTexture", descriptor => texels(descriptor.size));
})()`;

// The names of the buffers and textures that the page dropped and did not
// destroy.
export async function gpuGarbage(cdp) {
    await cdp.send("HeapProfiler.enable");
    await cdp.send("HeapProfiler.collectGarbage");
    await cdp.send("HeapProfiler.disable");
    return cdp.evaluate("window.__gpuGarbage()");
}
