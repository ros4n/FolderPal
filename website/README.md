# FolderPal checkout

Use Node.js 22.14 or newer. In this directory run `npm ci`, `npm test`, then `npm start`. Preview at http://127.0.0.1:3000. Without credentials checkout stays disabled. Tests simulate Stripe.

## Production

1. Run server.mjs behind HTTPS with rate limits and persistent storage. Never serve the repository as static files or log request bodies. HOST and PORT default to 127.0.0.1 and 3000.
2. Set FOLDERPAL_SITE_URL to the public HTTPS origin without a path. Optionally set FOLDERPAL_DOWNLOAD_URL to the HTTPS installer link.
3. Set FOLDERPAL_PURCHASE_DB and FOLDERPAL_SIGNING_KEY_FILE to private SQLite and key paths outside the repository. Run `npm run keys` once to create the Ed25519 key and print the public key. Restrict access and back up both files.
4. Configure [Stripe Checkout fulfillment](https://docs.stripe.com/checkout/fulfillment) at /api/stripe-webhook on that origin for checkout.session.completed and checkout.session.async_payment_succeeded. Preserve the raw body and [signature](https://docs.stripe.com/webhooks/signature). Set STRIPE_SECRET_KEY and STRIPE_WEBHOOK_SECRET on the server only. Leave FOLDERPAL_STRIPE_MODE unset and start the server.
5. In a separate desktop build shell set only FOLDERPAL_SITE_URL and FOLDERPAL_PRO_PUBLIC_KEY (64 hex characters) for licensing. Leave FOLDERPAL_STRIPE_TEST unset. Run `npm run tauri build` at the repository root. Rebuild if the origin or public key changes.

## Sandbox

Use separate keys, database and webhook secret. Set FOLDERPAL_STRIPE_MODE=test on the server with a Stripe test key and FOLDERPAL_SITE_URL=http://127.0.0.1:3000. Forward sandbox webhooks to the endpoint above. Use the same origin, sandbox public key and FOLDERPAL_STRIPE_TEST=1 in the desktop shell with `npm run tauri dev`. Test payment, cancellation, activation, restart and refund before launch.

## Access

Checkout charges US$20 once. Save the code on the return page. There is no automatic email delivery. Keep the URL and code private. Anyone with the code can use it on another PC.

The app saves the code and requests a signed response to a fresh challenge at startup and during renewal. Renewal starts after about 45 minutes. A successful check lasts up to an hour in memory. Refunds, disputes and server outages prevent renewal.
