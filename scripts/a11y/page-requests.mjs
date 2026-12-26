// The files that a page asks for while it opens, some of them with an answer
// that a check gives in the server's place.
import assert from "node:assert/strict";
import { ENABLE_MIRROR } from "./cdp.mjs";

// Answers as the DevTools method that gives them, its parameters and the
// milliseconds before it, or a function that gives such an answer.
export const NO_ANSWER = ["Fetch.failRequest", { errorReason: "ConnectionReset" }];
export const WRONG_ANSWER = ["Fetch.fulfillRequest", { responseCode: 503 }];
export const LATE_ANSWER = ["Fetch.continueRequest", {}, 3_000];
export const OWN_ANSWER = ["Fetch.continueRequest", {}];

const SHOWS_TEXT = "!!document.querySelector('span[data-cranpose-node]')";

const pathOf = url => new URL(url).pathname;

export function pageRequests(cdp, url) {
    let requests = [];
    let left = {};
    cdp.ws.addEventListener("message", ({ data }) => {
        const { method, params } = JSON.parse(data);
        if (method === "Network.requestWillBeSent") {
            const { stack, url: from } = params.initiator;
            const callers = [from, ...(stack?.callFrames ?? []).map(frame => frame.url)].filter(Boolean).map(pathOf);
            const file = pathOf(params.request.url);
            requests.push({ file, by: callers.find(caller => caller !== pathOf(url)) ?? pathOf(url) });
        }
        if (method !== "Fetch.requestPaused") return;
        const file = pathOf(params.request.url);
        const next = left[Object.keys(left).find(end => file.endsWith(end))]?.shift() ?? OWN_ANSWER;
        const [answer, how, after = 0] = typeof next === "function" ? next() : next;
        setTimeout(() => cdp.send(answer, { requestId: params.requestId, ...how }), after);
    });

    // Opens the page and gives the files that it asked for until `ready` holds
    // in it, which is once its app shows a text.
    async function open({ query = "", ready = SHOWS_TEXT } = {}) {
        await cdp.send("Page.navigate", { url: "about:blank" });
        requests = [];
        await cdp.send("Page.navigate", { url: url + query });
        if (ready === SHOWS_TEXT) await cdp.until(ENABLE_MIRROR);
        await cdp.until(ready);
        return requests.map(({ file }) => file);
    }

    // Opens the page while `answers`, a list for each end of a file's path, get
    // the requests for such files, one each. A request beyond them goes to the
    // server.
    async function openWith(answers) {
        left = answers;
        await cdp.send("Fetch.enable", { patterns: Object.keys(left).map(end => ({ urlPattern: `*${end}` })) });
        const files = await open();
        await cdp.send("Fetch.disable");
        for (const [end, unasked] of Object.entries(left)) assert.equal(unasked.length, 0, `the page asks for ${end}`);
        return files;
    }

    // Who asked for the files named `name` since the page opened, in their
    // order. The document's early script passes the requests of other scripts
    // on, so a request with any other script among its callers is that one's.
    const askedBy = name => requests.filter(({ file }) => file.endsWith(name)).map(({ by }) => by);

    return { open, openWith, askedBy };
}
