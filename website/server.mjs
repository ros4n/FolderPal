import {createSite} from "./http.mjs";
import { readFileSync } from "node:fs";
import { createPrivateKey } from "node:crypto";
import Stripe from "stripe";
import { payments } from "./payments.mjs";

const env = process.env;
const live = env.FOLDERPAL_STRIPE_MODE !== "test";
let service;
if (env.STRIPE_SECRET_KEY) {
  const url = new URL(env.FOLDERPAL_SITE_URL);
  if (
    (live && url.protocol !== "https:") ||
    (!live && url.hostname !== "localhost" && url.hostname !== "127.0.0.1") ||
    !env.STRIPE_SECRET_KEY.startsWith(live ? "sk_live_" : "sk_test_") ||
    !env.STRIPE_WEBHOOK_SECRET ||
    !env.FOLDERPAL_SIGNING_KEY_FILE ||
    !env.FOLDERPAL_PURCHASE_DB
  )
    throw new Error("Check the checkout environment before starting FolderPal.");
  service = payments({
    origin: url.origin,
    live,
    stripe: new Stripe(env.STRIPE_SECRET_KEY),
    webhookSecret: env.STRIPE_WEBHOOK_SECRET,
    privateKey: createPrivateKey(readFileSync(env.FOLDERPAL_SIGNING_KEY_FILE)),
    dbPath: env.FOLDERPAL_PURCHASE_DB,
  });
}

createSite(service,env).listen(Number(env.PORT || 3000), env.HOST || "127.0.0.1");
