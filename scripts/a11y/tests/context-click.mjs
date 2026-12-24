import { ENABLE_MIRROR } from "../cdp.mjs";

const CONTROL = 2;

// On a Mac a click with Control held is one of the right button, so it presses no button of the page. On every
// other system it is an ordinary click. The click after it tells when the page is through with both: only the
// right count of the first one leads to the sum that the check waits for.
export async function checkContextClick({ send, until, evaluate, report, url, counter }) {
    const userAgent = await evaluate("navigator.userAgent");
    for (const [platform, next, sum] of [["Linux x86_64", "Increment", 2], ["MacIntel", "Decrement", -1]]) {
        await send("Emulation.setUserAgentOverride", { userAgent, platform });
        await send("Page.navigate", { url });
        await until(ENABLE_MIRROR);
        await until(`!!document.querySelector('[data-cranpose-node][aria-label="Increment"]')`);
        await evaluate("new Promise(resolve => setTimeout(resolve, 500))");
        const before = await evaluate(counter);
        for (const [button, modifiers] of [["Increment", CONTROL], [next, 0]]) {
            const at = await evaluate(`(() => {
                const { x, y, width, height } = document.querySelector('[data-cranpose-node][aria-label="${button}"]').getBoundingClientRect();
                return { x: x + width / 2, y: y + height / 2 };
            })()`);
            for (const [type, buttons] of [["mousePressed", 1], ["mouseReleased", 0]]) {
                await send("Input.dispatchMouseEvent", { type, ...at, button: "left", buttons, clickCount: 1, modifiers });
            }
        }
        await until(`${counter} === ${before + sum}`);
    }
    await send("Emulation.setUserAgentOverride", { userAgent });
    report.push("a click with Control held is one of the right button on a Mac alone");
}
