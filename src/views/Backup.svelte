<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import { app, attempt } from "../lib/store.svelte";
  import { askConfirm } from "../lib/confirm.svelte";
  import { formatSize } from "../lib/format";
  const folders = $derived(app.status?.folders.filter((f) => f.enabled) ?? []);
  const source = $derived(folders.find((f) => f.id === app.folder) ?? folders[0]);
  let repo = $state(localStorage.getItem("backup-repo") ?? ""),
    respect = $state(false),
    busy = $state(false);
  let ids = $state<string[]>([]),
    id = $state(""),
    summary = $state(""),
    issues = $state<string[]>([]);
  type Report = {
    ids: string[];
    issues: string[];
    files: number;
    stored: number;
    bytes: number;
    skipped: string[];
    checked: number;
  };
  async function choose() {
    const path = await open({ directory: true, title: "Choose a dedicated repository folder" });
    if (typeof path === "string") {
      repo = path;
      localStorage.setItem("backup-repo", repo);
      ids = [];
      id = "";
      summary = "";
      issues = [];
    }
  }
  async function run(action: string) {
    const overwrite = action === "restore";
    if (
      overwrite &&
      !(await askConfirm({
        title: "Restore and overwrite matching files?",
        message:
          "Restore " +
          new Date(+id).toLocaleString() +
          " to " +
          source.path +
          ". Existing files with the same paths will be replaced. Other files remain.",
        confirmLabel: "Restore",
        tone: "danger",
      }))
    )
      return;
    busy = true;
    summary = "";
    issues = [];
    await attempt(async () => {
      const call = (operation: string) =>
        invoke<Report>("backup", { request: { repo, action: operation, folder: source.id, respect, overwrite, id } });
      const result = await call(action);
      issues = result.issues ?? result.skipped ?? [];
      if (action === "create") {
        summary =
          result.files +
          " files · " +
          formatSize(result.bytes) +
          " read · " +
          formatSize(result.stored) +
          " new compressed data";
        const list = await call("list");
        ids = list.ids;
        id = ids[0] ?? "";
      } else if (overwrite) summary = result.files + " files restored";
      else {
        ids = result.ids;
        id = ids[0] ?? "";
        summary =
          action === "verify"
            ? result.checked + " file records checked across the repository · " + issues.length + " issues"
            : ids.length + " snapshots for this folder";
      }
    });
    busy = false;
  }
</script>

<section class="space-y-4 p-5">
  <h2 class="text-lg">Backup center</h2>
  <div class="card space-y-4 p-5">
    <label>
      <span class="label">Watched source</span>
      <select
        class="input"
        value={source?.id}
        disabled={busy}
        onchange={(e) => {
          app.folder = +e.currentTarget.value;
          ids = [];
          id = "";
          summary = "";
          issues = [];
        }}
      >
        {#each folders as f}<option value={f.id}>{f.path}</option>{/each}
      </select>
    </label>
    <div>
      <span class="label">Repository</span>
      <div class="flex items-center gap-3">
        <button class="btn" disabled={busy} onclick={choose}>Choose folder</button><span class="selectable break-all">
          {repo || "Choose a separate location outside watched folders."}
        </span>
      </div>
    </div>
    <label class="flex items-center gap-2">
      <input type="checkbox" bind:checked={respect} disabled={busy} />Respect ignore patterns
    </label>
    <p class="helper-text">
      {source?.recursive ? "Includes subfolders." : "Top-level files only."} Snapshots are signed and unencrypted. Close active
      editors when possible. Changed or unreadable files are reported below.
    </p>
    <div class="flex gap-2">
      <button class="btn btn-primary" disabled={!repo || !source || busy} onclick={() => run("create")}>
        Back up now
      </button>
      <button class="btn" disabled={!repo || !source || busy} onclick={() => run("list")}>List snapshots</button>
      <button class="btn" disabled={!repo || !source || busy} onclick={() => run("verify")}>Verify repository</button>
    </div>
  </div>
  {#if ids.length}
    <div class="card flex items-center gap-3 p-4">
      <select class="input flex-1" aria-label="Snapshot" bind:value={id} disabled={busy}>
        {#each ids as key}<option value={key}>{new Date(+key).toLocaleString()}</option>{/each}
      </select>
      <button class="btn" disabled={busy || !id} onclick={() => run("restore")}>Restore to original folder</button>
    </div>
  {/if}
  <p role="status">{busy ? "Working…" : summary}</p>
  {#if issues.length}<div class="card selectable space-y-1 break-all p-4 text-amber-200">
      <strong>Skipped files or verification issues ({issues.length})</strong>{#each issues as issue}<p>
          {issue}
        </p>{/each}
    </div>{/if}
</section>
