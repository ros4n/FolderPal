<script lang="ts">
  import { api, type Settings } from "../lib/api";
  import { attempt, refreshStatus, toast } from "../lib/store.svelte";

  let settings = $state<Settings | null>(null);
  let ignoreText = $state("");
  let saving = $state(false);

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
</script>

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
        <span class="helper-text">
          Matching files and folders are excluded from tracking and rule checks.
        </span>
      </label>

      <button class="btn btn-primary" disabled={saving}>Save settings</button>
    </form>
  {/if}
</div>
