import {createServer} from "node:http";
import {readFileSync} from "node:fs";
import {PaymentError} from "./payments.mjs";

export function createSite(service,env={}){
const types = {
  html: "text/html; charset=utf-8",
  js: "text/javascript; charset=utf-8",
  css: "text/css",
  svg: "image/svg+xml",
  ttf: "font/ttf",
  woff2: "font/woff2",
  txt: "text/plain",
};
return createServer(async (req, res) => {
  res.setHeader("Cache-Control", "no-store");
  res.setHeader("X-Content-Type-Options", "nosniff");
  res.setHeader("Referrer-Policy", "no-referrer");
  res.setHeader(
    "Content-Security-Policy",
    "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; object-src 'none'",
  );
  const json = (status, body) => {
    res.writeHead(status, { "Content-Type": "application/json" });
    res.end(JSON.stringify(body));
  };
  try {
    const path = new URL(req.url, "http://localhost").pathname;
    if (req.method === "GET") {
      const file = path === "/" ? "/index.html" : path;
      if (file === "/download" && !env.FOLDERPAL_DOWNLOAD_URL?.startsWith("https://")) {
        res.writeHead(503, { "Content-Type": "text/html; charset=utf-8" });
        return res.end(
          '<link rel="stylesheet" href="/assets/styles.css"><body class="receipt"><main><h1>Download coming soon</h1><a class="btn btn-primary" href="/">Back to FolderPal</a></main>',
        );
      }
      if (file === "/download") {
        res.writeHead(302, { Location: env.FOLDERPAL_DOWNLOAD_URL });
        return res.end();
      }
      if (
        !["/index.html", "/success.html"].includes(file) &&
        !/^\/assets\/(?:fonts\/)?[a-z0-9_.-]+\.(css|js|svg|ttf|woff2|txt)$/i.test(file)
      )
        return json(404, { error: "Not found" });
      const bytes = readFileSync(new URL("." + file, import.meta.url));
      res.writeHead(200, { "Content-Type": types[file.split(".").at(-1)] });
      return res.end(bytes);
    }
    if (req.method !== "POST" || !path.startsWith("/api/")) return json(405, { error: "Method not allowed" });
    if (!service) return json(503, { error: "Checkout is not available yet. You have not been charged." });
    const webhook = path === "/api/stripe-webhook";
    if (!webhook && !req.headers["content-type"]?.startsWith("application/json"))
      return json(415, { error: "JSON required." });
    let size = 0;
    const chunks = [];
    for await (const chunk of req) {
      size += chunk.length;
      if (size > (webhook ? 524288 : 4096)) return json(413, { error: "Request too large." });
      chunks.push(chunk);
    }
    const raw = Buffer.concat(chunks);
    if (webhook) return json(200, await service.webhook(raw, req.headers["stripe-signature"]));
    const body = JSON.parse(raw.toString());
    if (path === "/api/checkout") return json(200, await service.checkout());
    if (path === "/api/license") return json(200, await service.fulfill(body.session));
    if (path === "/api/activate") return json(200, await service.activate(body));
    return json(404, { error: "Not found" });
  } catch (e) {
    if (e instanceof PaymentError) return json(e.status, { error: e.message });
    if (e instanceof SyntaxError || e.code === "resource_missing") return json(400, { error: "Invalid request." });
    if (e.code === "ENOENT") return json(404, { error: "Not found" });
    console.error("Payment service error", e.type ?? e.name);
    return json(502, { error: "Could not verify payment. Retry or contact support before paying again." });
  }
});
}
