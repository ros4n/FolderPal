<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { app, attempt, toast } from "../lib/store.svelte";
  import { askConfirm } from "../lib/confirm.svelte";
  import { api } from "../lib/api";
  import { formatSize } from "../lib/format";
  type Group = { hash: string; bytes: number; paths: string[] };
  const folders = $derived(app.status?.folders.filter((f) => f.enabled) ?? []);
  const folder = $derived(folders.find((f) => f.id === app.folder)?.id ?? folders[0]?.id);
  let min = $state(1),
    busy = $state(false),
    groups = $state<Group[] | null>(null),
    paths = $state<string[]>([]);
  const reclaim = $derived(groups?.reduce((n, g) => n + g.bytes * (g.paths.length - 1), 0) ?? 0);
  async function run(action: "scan" | "undo" | "move") {
    if (
      action === "move" &&
      !(await askConfirm({
        title: "Quarantine selected files?",
        message: "Move " + paths.length + " copies to FolderPal storage. You can undo this batch.",
        confirmLabel: "Quarantine",
      }))
    )
      return;
    busy = true;
    await attempt(async () => {
      if (action === "scan") {
        groups = null;
        paths = [];
        await api.scanFolders(folder);
        groups = await invoke<Group[]>("duplicates", { folder, min });
      } else {
        await invoke("duplicate_batch", { folder, paths: action === "undo" ? null : $state.snapshot(paths) });
        toast(action === "undo" ? "Files restored" : "Copies quarantined");
        groups = null;
        paths = [];
      }
    });
    busy = false;
  }
  async function rule() {
    await attempt(async () => {
      await api.saveRule({
        target: "file",
        name: "No duplicate content",
        folderId: folder,
        enabled: true,
        severity: "warning",
        scope: null,
        id: null,
        spec: { type: "no_duplicates" },
      });
      toast("Duplicate rule added");
    });
  }
</script>

<section class="space-y-4">
  <div class="card flex flex-wrap items-end gap-3 p-4">
    <label class="min-w-48 flex-1">
      <span class="label">Watched folder</span>
      <select
        class="input"
        disabled={busy}
        value={folder}
        onchange={(e) => {
          app.folder = +e.currentTarget.value;
          groups = null;
          paths = [];
        }}
      >
        {#each folders as f}<option value={f.id}>{f.path}</option>{/each}
      </select>
    </label>
    <label>
      <span class="label">Minimum bytes</span><input class="input w-32" type="number" min="0" bind:value={min} />
    </label>
    <button class="btn btn-primary" disabled={busy || !folder} onclick={() => run("scan")}>Find duplicates</button>
    <button class="btn" disabled={busy || !folder || !app.pro?.active} onclick={() => run("undo")}>
      Undo last batch
    </button>
  </div>
  {#if !app.pro?.active}
    <div class="toolbar">
      <p class="muted mr-auto">Find duplicates for free. Quarantine and undo require Pro.</p>
      <button class="btn btn-sm" onclick={() => (app.view = "settings")}>View Pro</button>
    </div>
  {/if}
  {#if groups?.length}
    <div class="toolbar">
      <strong class="mr-auto">
        {groups.length}
        {groups.length === 1 ? "group" : "groups"} · {formatSize(reclaim)} reclaimable
      </strong>
      <button class="btn" onclick={rule}>Create no-duplicates rule</button>
      <button class="btn btn-danger" disabled={busy || !paths.length || !app.pro?.active} onclick={() => run("move")}>
        Quarantine {paths.length}
        {paths.length === 1 ? "copy" : "copies"}
      </button>
    </div>
    {#each groups as g}
      <div class="card space-y-2 p-4">
        <p>{formatSize(g.bytes)} each · {formatSize(g.bytes * (g.paths.length - 1))} reclaimable</p>
        {#each g.paths as path}
          <label class="flex items-center gap-3 break-all text-sm">
            <input
              type="checkbox"
              bind:group={paths}
              value={path}
              disabled={!app.pro?.active ||
                busy ||
                (!paths.includes(path) && g.paths.filter((p) => !paths.includes(p)).length === 1)}
            />
            <span class="w-24 shrink-0 text-xs">{paths.includes(path) ? "Quarantine" : "Keep"}</span>{path}
          </label>
        {/each}
      </div>
    {/each}
  {:else}
    <p class="empty-copy">
      {busy
        ? "Working…"
        : groups
          ? "No identical files found."
          : folder
            ? "Scan a watched folder to compare files with identical content."
            : "Add a watched folder in Folders first."}
    </p>
  {/if}
</section>
