// Cloudflare Worker: CORS proxy for xkcd API and images.
// Deploy: npx wrangler deploy
// Free tier: 100k requests/day.

const ALLOWED_EXACT_ORIGINS = new Set(["https://samoylenkodmitry.github.io"]);
const ALLOWED_LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1"]);
const ALLOWED_UPSTREAM_HOSTS = new Set(["xkcd.com", "imgs.xkcd.com"]);
const MAX_REDIRECTS = 3;

export function isAllowedOrigin(origin) {
  if (!origin) return false;
  let parsed;
  try {
    parsed = new URL(origin);
  } catch {
    return false;
  }
  if (parsed.origin !== origin) return false;
  if (ALLOWED_EXACT_ORIGINS.has(parsed.origin)) return true;
  return parsed.protocol === "http:" && ALLOWED_LOOPBACK_HOSTS.has(parsed.hostname);
}

export function isAllowedUpstream(rawUrl) {
  if (!rawUrl) return false;
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  return (
    parsed.protocol === "https:" &&
    ALLOWED_UPSTREAM_HOSTS.has(parsed.hostname) &&
    !parsed.port &&
    !parsed.username &&
    !parsed.password
  );
}

async function fetchValidatedUpstream(target, fetchImpl = fetch) {
  let current = target;
  for (let hop = 0; hop <= MAX_REDIRECTS; hop += 1) {
    const response = await fetchImpl(current, {
      headers: { "User-Agent": "cranpose/0.1" },
      redirect: "manual",
    });
    if (response.status >= 300 && response.status < 400) {
      const location = response.headers.get("Location");
      if (!location) {
        return response;
      }
      if (hop === MAX_REDIRECTS) {
        return new Response("Too many upstream redirects", { status: 502 });
      }
      let next;
      try {
        next = new URL(location, current).href;
      } catch {
        return new Response("Upstream redirect not allowed", { status: 403 });
      }
      if (!isAllowedUpstream(next)) {
        return new Response("Upstream redirect not allowed", { status: 403 });
      }
      current = next;
      continue;
    }
    return response;
  }
  return new Response("Too many upstream redirects", { status: 502 });
}

export async function handleRequest(request, fetchImpl = fetch) {
  const origin = request.headers.get("Origin") || "";

  if (request.method === "OPTIONS") {
    if (!isAllowedOrigin(origin)) {
      return new Response("Origin not allowed", {
        status: 403,
        headers: { Vary: "Origin" },
      });
    }
    return new Response(null, {
      status: 204,
      headers: corsHeaders(origin),
    });
  }

  if (request.method !== "GET") {
    return new Response("Method not allowed", { status: 405 });
  }

  if (!isAllowedOrigin(origin)) {
    return new Response("Origin not allowed", {
      status: 403,
      headers: { Vary: "Origin" },
    });
  }

  const url = new URL(request.url);
  const target = url.searchParams.get("url");

  if (!target) {
    return new Response("Missing ?url= parameter", { status: 400 });
  }

  if (!isAllowedUpstream(target)) {
    return new Response("Upstream not allowed", { status: 403 });
  }

  const upstream = await fetchValidatedUpstream(target, fetchImpl);
  return new Response(upstream.body, {
    status: upstream.status,
    headers: {
      "Content-Type": upstream.headers.get("Content-Type") || "application/octet-stream",
      ...corsHeaders(origin),
    },
  });
}

export default {
  fetch(request) {
    return handleRequest(request);
  },
};

function corsHeaders(origin) {
  return {
    "Access-Control-Allow-Origin": origin,
    "Access-Control-Allow-Methods": "GET, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
    "Access-Control-Max-Age": "86400",
    Vary: "Origin",
  };
}
