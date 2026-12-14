<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  let menu = $state(false);
  async function explorer(enabled: boolean | null) {
    const value = await attempt(() => invoke<boolean>("explorer_menu", { enabled }));
    if (value !== undefined) menu = value;
  }
  void explorer(null);
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type Settings } from "../lib/api";
  import { app, attempt, refreshStatus, toast } from "../lib/store.svelte";

  let settings = $state<Settings | null>(null);
  let ignoreText = $state("");
  let saving = $state(false);
  let license = $state("");
  let verifying = $state(false);
  let activating = $state(false);
  let fingerprint = $state("");

  void attempt(api.getSettings).then((loaded) => {
    if (!loaded) return;
    settings = loaded;
    ignoreText = loaded.ignorePatterns.join("\n");
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!settings) return;
    saving = true;
    const next: Settings = {
      ...$state.snapshot(settings),
      ignorePatterns: ignoreText
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean),
    };
    try {
      await api.saveSettings(next);
      toast("Settings saved");
      await refreshStatus();
    } catch (error) {
      toast(String(error), "error");
    }
    saving = false;
  }

  async function activate(event: SubmitEvent) {
    event.preventDefault();
    activating = true;
    await attempt(async () => {
      app.pro = await api.activatePro(license.trim());
      license = "";
      toast("FolderPal Pro activated");
    });
    activating = false;
  }

  async function verifyReport() {
    verifying = true;
    fingerprint = "";
    await attempt(async () => {
      const pdf = await open({ title: "Select the delivery PDF", filters: [{ name: "PDF", extensions: ["pdf"] }] });
      if (typeof pdf !== "string") return;
      const signed = await open({
        title: "Select the signed manifest",
        filters: [{ name: "Manifest", extensions: ["json"] }],
      });
      if (typeof signed !== "string") return;
      fingerprint = await api.verifyDeliveryReport(signed, pdf);
      toast("Signature and PDF hash verified");
    });
    verifying = false;
  }
</script>

<section class="card m-5 p-4">
  <label class="flex items-center gap-2">
    <input type="checkbox" checked={menu} onchange={(e) => void explorer(e.currentTarget.checked)} />Show FolderPal in
    File Explorer
  </label>
  <p class="helper-text mt-2">
    Adds Search, Rules, Duplicates and Backup for this Windows account. On Windows 11 choose Show more options.
  </p>
</section>

<div class="h-full overflow-y-auto p-6">
  <h2 class="mb-4 text-base font-semibold text-white">Settings</h2>
  {#if settings}
    <form class="max-w-2xl space-y-4" onsubmit={save}>
      <div class="card divide-y divide-slate-800">
        <label class="flex items-center justify-between gap-6 px-4 py-3">
          <span>
            <span class="block font-medium text-slate-100">Violation alerts</span>
            <span class="helper-text">Show an alert inside FolderPal when a file breaks a folder rule.</span>
          </span>
          <input type="checkbox" class="size-4 accent-indigo-500" bind:checked={settings.notifications} />
        </label>
        <label class="flex items-center justify-between gap-6 px-4 py-3">
          <span>
            <span class="block font-medium text-slate-100">Keep running in the system tray</span>
            <span class="helper-text">Keep monitoring after you close the window.</span>
          </span>
          <input type="checkbox" class="size-4 accent-indigo-500" bind:checked={settings.closeToTray} />
        </label>
        <label class="flex items-center justify-between gap-6 px-4 py-3">
          <span>
            <span class="block font-medium text-slate-100">Use the NTFS USN journal when available</span>
            <span class="helper-text">
              Improve rename and move tracking. Uses standard monitoring when the journal is unavailable.
            </span>
          </span>
          <input type="checkbox" class="size-4 accent-indigo-500" bind:checked={settings.useUsn} />
        </label>
        <label class="flex items-center justify-between gap-6 px-4 py-3">
          <span>
            <span class="block font-medium text-slate-100">Duplicate check size limit (MB)</span>
            <span class="helper-text">FolderPal tracks larger files and skips them during duplicate checks.</span>
          </span>
          <input type="number" class="input w-28" min="1" step="1" bind:value={settings.maxHashMb} required />
        </label>
      </div>

      <label class="block">
        <span class="field-title">Ignored names</span>
        <span class="helper-text mb-2">Enter one name or pattern per line. Use * and ? as wildcards.</span>
        <textarea class="input h-48 font-mono" bind:value={ignoreText} spellcheck="false"></textarea>
        <span class="helper-text"> Matching files and folders are excluded from tracking and rule checks. </span>
      </label>

      <button class="btn btn-primary" disabled={saving}>Save settings</button>
    </form>
  {/if}
  <section class="card mt-5 max-w-2xl space-y-2 p-4">
    <h2 class="font-medium">Delivery report verification</h2>
    <button class="btn" disabled={verifying} onclick={verifyReport}>
      {verifying ? "Verifying…" : "Verify signed PDF"}
    </button>
    {#if fingerprint}
      <p class="selectable break-all text-xs">
        Signer fingerprint {fingerprint}. Compare it with the signer’s trusted fingerprint.
      </p>
    {/if}
  </section>
  <section class="card mt-5 max-w-2xl space-y-2 p-4">
    <h2 class="font-medium">FolderPal Pro</h2>
    {#if app.pro?.active}
      <p class="helper-text">
        {app.pro.configured ? "Your license is active." : "Pro features are enabled in this development build."}
      </p>
    {:else if app.pro?.configured}
      <form class="space-y-2" onsubmit={activate}>
        <label class="block">
          <span class="helper-text">Paste your signed Pro license</span>
          <textarea class="input h-24 font-mono" bind:value={license} maxlength="4096" required spellcheck="false"
          ></textarea>
        </label>
        <button class="btn btn-primary" disabled={activating}>Activate Pro</button>
      </form>
    {:else if app.pro}
      <p class="helper-text">Pro activation is unavailable in this build.</p>
    {/if}
  </section>
</div>
