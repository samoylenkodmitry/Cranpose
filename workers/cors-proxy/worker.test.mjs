import assert from "node:assert/strict";
import test from "node:test";
import { handleRequest, isAllowedOrigin, isAllowedUpstream } from "./worker.js";

test("isAllowedOrigin accepts exact GitHub Pages and HTTP loopback origins", () => {
  assert.equal(isAllowedOrigin("https://samoylenkodmitry.github.io"), true);
  assert.equal(isAllowedOrigin("http://localhost"), true);
  assert.equal(isAllowedOrigin("http://localhost:8080"), true);
  assert.equal(isAllowedOrigin("http://127.0.0.1"), true);
  assert.equal(isAllowedOrigin("http://127.0.0.1:5173"), true);
});

test("isAllowedOrigin rejects prefix bypasses and non-loopback hosts", () => {
  assert.equal(isAllowedOrigin(""), false);
  assert.equal(isAllowedOrigin("https://samoylenkodmitry.github.io.evil.tld"), false);
  assert.equal(isAllowedOrigin("http://localhost.evil.tld"), false);
  assert.equal(isAllowedOrigin("http://127.0.0.1.evil.tld"), false);
  assert.equal(isAllowedOrigin("http://localhost@evil.tld"), false);
  assert.equal(isAllowedOrigin("http://samoylenkodmitry.github.io"), false);
  assert.equal(isAllowedOrigin("https://localhost"), false);
  assert.equal(isAllowedOrigin("https://samoylenkodmitry.github.io/path"), false);
});

test("isAllowedUpstream accepts only xkcd HTTPS hosts without credentials or ports", () => {
  assert.equal(isAllowedUpstream("https://xkcd.com/info.0.json"), true);
  assert.equal(isAllowedUpstream("https://imgs.xkcd.com/comics/test.png"), true);
  assert.equal(isAllowedUpstream("http://xkcd.com/info.0.json"), false);
  assert.equal(isAllowedUpstream("https://xkcd.com.evil.tld/info.0.json"), false);
  assert.equal(isAllowedUpstream("https://user@xkcd.com/info.0.json"), false);
  assert.equal(isAllowedUpstream("https://xkcd.com:8443/info.0.json"), false);
});

test("OPTIONS preflight rejects disallowed origins without reflecting CORS headers", async () => {
  const denied = await handleRequest(
    new Request("https://proxy.example/?url=https://xkcd.com/info.0.json", {
      method: "OPTIONS",
      headers: { Origin: "https://samoylenkodmitry.github.io.evil.tld" },
    }),
  );
  assert.equal(denied.status, 403);
  assert.equal(denied.headers.get("Access-Control-Allow-Origin"), null);

  const allowed = await handleRequest(
    new Request("https://proxy.example/?url=https://xkcd.com/info.0.json", {
      method: "OPTIONS",
      headers: { Origin: "https://samoylenkodmitry.github.io" },
    }),
  );
  assert.equal(allowed.status, 204);
  assert.equal(
    allowed.headers.get("Access-Control-Allow-Origin"),
    "https://samoylenkodmitry.github.io",
  );
});

test("redirects stay within allowed xkcd hosts and block external targets", async () => {
  const seen = [];
  const fakeFetch = async (url, init) => {
    seen.push({ url, redirect: init.redirect });
    if (url === "https://xkcd.com/latest") {
      return new Response(null, {
        status: 302,
        headers: { Location: "/info.0.json" },
      });
    }
    if (url === "https://xkcd.com/info.0.json") {
      return new Response('{"num":1}', {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    return new Response(null, {
      status: 302,
      headers: { Location: "https://evil.tld/secret" },
    });
  };

  const ok = await handleRequest(
    new Request("https://proxy.example/?url=https://xkcd.com/latest", {
      headers: { Origin: "http://localhost:8080" },
    }),
    fakeFetch,
  );
  assert.equal(ok.status, 200);
  assert.equal(await ok.text(), '{"num":1}');
  assert.deepEqual(
    seen.map((entry) => entry.redirect),
    ["manual", "manual"],
  );

  const blocked = await handleRequest(
    new Request("https://proxy.example/?url=https://xkcd.com/evil", {
      headers: { Origin: "http://localhost:8080" },
    }),
    fakeFetch,
  );
  assert.equal(blocked.status, 403);
});
