import { generateKeyPairSync } from "node:crypto";
import { writeFileSync } from "node:fs";
const path = process.env.FOLDERPAL_SIGNING_KEY_FILE;
if (!path) throw new Error("Set FOLDERPAL_SIGNING_KEY_FILE to a new secure file outside the repository.");
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
writeFileSync(path, privateKey.export({ type: "pkcs8", format: "pem" }), { flag: "wx", mode: 0o600 });
console.log(
  "FOLDERPAL_PRO_PUBLIC_KEY=" + publicKey.export({ type: "spki", format: "der" }).subarray(-32).toString("hex"),
);
