import { createHash, sign } from "node:crypto";
import { DatabaseSync } from "node:sqlite";

const SKU = "folderpal-pro-v2";
const digest = (value) => createHash("sha256").update(value).digest("hex");
export class PaymentError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}
export function eligible(s, live) {
  const intent = s.payment_intent;
  const charge = intent?.latest_charge;
  return (
    s.livemode === live &&
    s.status === "complete" &&
    s.mode === "payment" &&
    s.payment_status === "paid" &&
    s.currency === "usd" &&
    s.amount_total === 2000 &&
    s.metadata?.sku === SKU &&
    intent?.status === "succeeded" &&
    intent.currency === "usd" &&
    intent.amount_received === 2000 &&
    intent.livemode === live &&
    charge?.paid === true &&
    charge.captured === true &&
    charge.amount_refunded === 0 &&
    charge.refunded === false &&
    charge.disputed === false
  );
}

export function payments({ stripe, origin, live, privateKey, webhookSecret, dbPath }) {
  if (privateKey.asymmetricKeyType !== "ed25519") throw new Error("Expected an Ed25519 key");
  const db = new DatabaseSync(dbPath);
  db.exec(
    "CREATE TABLE IF NOT EXISTS purchases (code_hash TEXT PRIMARY KEY, session TEXT UNIQUE NOT NULL, payment TEXT UNIQUE NOT NULL)",
  );
  const lookup = db.prepare("SELECT session FROM purchases WHERE code_hash=?");
  const save = db.prepare("INSERT INTO purchases VALUES(?,?,?) ON CONFLICT(session) DO NOTHING");
  async function fulfill(id) {
    if (typeof id !== "string" || !/^cs_(live|test)_[A-Za-z0-9]{10,200}$/.test(id))
      throw new PaymentError(400, "Invalid checkout reference.");
    const s = await stripe.checkout.sessions.retrieve(id, { expand: ["payment_intent.latest_charge"] });
    if (s.id !== id || !eligible(s, live))
      throw new PaymentError(403, "No eligible payment found. If payment is pending, retry in a moment.");
    // Deterministic issuance makes checkout retries and webhook redelivery converge.
    const code = "FP-" + digest(sign(null, Buffer.from("folderpal-code-v2\n" + id), privateKey));
    save.run(digest(code), id, s.payment_intent.id);
    return { code };
  }
  return {
    close: () => db.close(),
    async checkout() {
      const session = await stripe.checkout.sessions.create({
        mode: "payment",
        payment_method_types: ["card"],
        metadata: { sku: SKU },
        line_items: [
          {
            quantity: 1,
            price_data: {
              currency: "usd",
              unit_amount: 2000,
              product_data: { name: "FolderPal Pro", description: "One-time Windows license" },
            },
          },
        ],
        success_url: origin + "/success.html#session={CHECKOUT_SESSION_ID}",
        cancel_url: origin + "/#pricing",
      });
      if (session.livemode !== live || !session.url?.startsWith("https://checkout.stripe.com/"))
        throw new Error("Unexpected Checkout environment");
      return { url: session.url };
    },
    fulfill,
    async webhook(raw, signature) {
      let event;
      try {
        event = stripe.webhooks.constructEvent(raw, signature, webhookSecret);
      } catch {
        throw new PaymentError(400, "Invalid webhook signature.");
      }
      if (event.livemode !== live) throw new PaymentError(400, "Incorrect payment environment.");
      const s = event.data.object;
      if (
        ["checkout.session.completed", "checkout.session.async_payment_succeeded"].includes(event.type) &&
        s.metadata?.sku === SKU &&
        s.payment_status === "paid"
      ) {
        try {
          await fulfill(s.id);
        } catch (e) {
          if (e.status !== 403) throw e;
        }
      }
      return { received: true };
    },
    async activate({ code, nonce }) {
      if (
        typeof code !== "string" ||
        !/^FP-[a-f0-9]{64}$/.test(code) ||
        typeof nonce !== "string" ||
        !/^[a-f0-9]{64}$/.test(nonce)
      )
        throw new PaymentError(400, "Invalid activation request.");
      const record = lookup.get(digest(code));
      if (!record || (await fulfill(record.session)).code !== code) throw new PaymentError(403, "Unknown purchase.");
      const domain = live ? "folderpal-pro-v2" : "folderpal-pro-test-v2";
      const message = Buffer.from(domain + "\nusd\n2000\n" + code + "\n" + nonce);
      return { signature: sign(null, message, privateKey).toString("hex") };
    },
  };
}
