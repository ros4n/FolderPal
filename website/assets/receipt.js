const session = new URLSearchParams(location.hash.slice(1)).get("session");
const byId = (id) => document.getElementById(id);
const code = byId("code");
async function confirmPurchase() {
  byId("retry").hidden = true;
  try {
    if (!session) throw new Error();
    const response = await fetch("/api/license", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ session }),
    });
    const data = await response.json();
    if (!response.ok || !/^FP-[a-f0-9]{64}$/.test(data.code)) throw new Error();
    code.value = data.code;
    byId("heading").textContent = "Payment confirmed";
    byId("note").textContent =
      "You paid $20 USD for FolderPal Pro. Save your code, then paste it into Settings → FolderPal Pro and choose Activate Pro.";
    byId("activation").hidden = false;
  } catch {
    byId("heading").textContent = "Payment not confirmed";
    byId("note").textContent =
      "We could not verify this purchase yet. Retry here or contact support with your receipt before paying again.";
    byId("retry").hidden = false;
  }
}
byId("retry").onclick = confirmPurchase;
byId("copy").onclick = async () => {
  try {
    await navigator.clipboard.writeText(code.value);
    byId("copy").textContent = "Copied";
  } catch {
    code.select();
    byId("copy").textContent = "Press Ctrl+C to copy";
  }
};
byId("save").onclick = () => {
  const a = document.createElement("a");
  a.download = "FolderPal-Pro.txt";
  a.href = URL.createObjectURL(new Blob([code.value], { type: "text/plain" }));
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
};
confirmPurchase();
