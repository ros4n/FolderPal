<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { api, type FolderInfo, type Rule } from "../lib/api";
  import { askConfirm } from "../lib/confirm.svelte";
  import RuleEditor from "../components/RuleEditor.svelte";
  import DeliveryGate from "../components/DeliveryGate.svelte";
  import { describeSpec, severityStyle } from "../lib/format";
  import { app, attempt, refreshStatus, toast } from "../lib/store.svelte";

  let rules = $state<Rule[]>([]);
  let editing = $state<{ rule: Rule | null } | null>(null);

  type Pack = { folders: { id: number; path: string }[]; rules: Rule[] };
  let pack = $state<Pack | null>(null);
  let mapping = $state<Record<number, number>>({});
  let importing = $state(false);
  $effect(() => {
    if (app.createRule) editing = { rule: null };
  });
  async function packFile(output: boolean) {
    const filters = [{ name: "Rule pack", extensions: ["json"] }];
    const path = output ? await save({ filters, defaultPath: "rules.json" }) : await open({ filters });
    if (typeof path !== "string") return;
    const result = await attempt(() => invoke<Pack>("rule_pack", { path, export: output }));
    if (!result) return;
    if (output) {
      toast("Rule pack exported");
      return;
    }
    mapping = {};
    for (const f of result.folders) mapping[f.id] = folders.find((x) => x.path === f.path)?.id ?? 0;
    pack = result;
  }
  async function importRules() {
    if (!pack) return;
    importing = true;
    const mapped = $state.snapshot(pack.rules).map((rule) => ({
      ...rule,
      id: null,
      folderId: rule.folderId === null ? null : mapping[rule.folderId],
    }));
    await attempt(async () => {
      await invoke("import_rules", { rules: mapped });
      pack = null;
      toast("Rules imported");
    });
    importing = false;
    await loadRules();
  }
  const folders = $derived(app.status?.folders ?? []);

  const sourceLabel: Record<FolderInfo["source"], string> = {
    usn: "USN journal",
    notify: "Standard watcher",
    off: "Not monitored",
  };

  async function loadRules() {
    const list = await attempt(api.listRules);
    if (list) rules = list;
  }
  void loadRules();

  async function addFolder() {
    const path = await open({ directory: true, title: "Choose a folder to watch" });
    if (typeof path !== "string") return;
    if (await attempt(() => api.addFolder(path, true))) toast("Folder added; scanning it now");
    await refreshStatus();
  }

  async function updateFolder(folder: FolderInfo, change: Partial<Pick<FolderInfo, "recursive" | "enabled">>) {
    const next = { ...folder, ...change };
    await attempt(() => api.updateFolder(folder.id, next.recursive, next.enabled));
    await refreshStatus();
  }

  async function removeFolder(folder: FolderInfo) {
    const ok = await askConfirm({
      title: "Remove folder",
      message: `Stop watching ${folder.path}? Rules created only for this folder are removed too.`,
      confirmLabel: "Remove",
      tone: "danger",
    });
    if (!ok) return;
    await attempt(() => api.removeFolder(folder.id));
    await Promise.all([refreshStatus(), loadRules()]);
  }

  async function scan(folderId: number | null) {
    await attempt(async () => {
      await api.scanFolders(folderId);
      toast("Scan finished");
    });
  }

  async function toggleRule(rule: Rule) {
    await attempt(() => api.saveRule({ ...$state.snapshot(rule), enabled: !rule.enabled }));
    await loadRules();
  }

  async function deleteRule(rule: Rule) {
    const ok = await askConfirm({
      title: "Delete rule",
      message: `Delete the rule "${rule.name}"?`,
      confirmLabel: "Delete",
      tone: "danger",
    });
    if (!ok) return;
    await attempt(() => api.deleteRule(rule.id));
    await loadRules();
  }

  function folderName(id: number | null): string {
    if (id === null) return "All folders";
    return folders.find((f) => f.id === id)?.path ?? "Removed folder";
  }
</script>

<div class="space-y-6">
  <section>
    <div class="toolbar mb-3 justify-between">
      <div>
        <h2 class="text-base font-semibold text-white">Watched folders</h2>
        <p class="helper-text">FolderPal tracks changes and checks rules in these folders.</p>
      </div>
      <div class="flex gap-2">
        <button class="btn" onclick={() => scan(null)} disabled={folders.length === 0 || app.status?.scanning}>
          {app.status?.scanning ? "Scanning…" : "Scan all now"}
        </button>
        <button class="btn btn-primary" onclick={addFolder}>Add folder</button>
      </div>
    </div>

    <div class="card divide-y divide-slate-800">
      {#each folders as folder (folder.id)}
        <div class="flex flex-wrap items-center gap-4 px-4 py-3">
          <div class="min-w-0 flex-1">
            <div class="selectable truncate font-medium {folder.enabled ? 'text-slate-100' : 'text-slate-500'}">
              {folder.path}
            </div>
            <div class="muted mt-0.5 flex flex-wrap items-center gap-x-3 text-xs">
              {#if !folder.exists}
                <span class="text-rose-300">Folder is missing</span>
              {:else if !folder.enabled}
                <span>Paused</span>
              {:else}
                <span class={folder.source === "usn" ? "text-teal-300" : ""}>{sourceLabel[folder.source]}</span>
                <span>{folder.fileCount} file{folder.fileCount === 1 ? "" : "s"}</span>
                <span class={folder.activeViolations ? "text-amber-300" : "text-emerald-300"}>
                  {folder.activeViolations} violation{folder.activeViolations === 1 ? "" : "s"}
                </span>
              {/if}
            </div>
          </div>
          <label class="flex items-center gap-1.5 text-xs">
            <input
              type="checkbox"
              class="size-4 accent-indigo-500"
              checked={folder.recursive}
              onchange={(e) => updateFolder(folder, { recursive: e.currentTarget.checked })}
            />
            Sub-folders
          </label>
          <label class="flex items-center gap-1.5 text-xs">
            <input
              type="checkbox"
              class="size-4 accent-indigo-500"
              checked={folder.enabled}
              onchange={(e) => updateFolder(folder, { enabled: e.currentTarget.checked })}
            />
            Watching
          </label>
          <button
            class="btn btn-sm"
            onclick={() => attempt(() => api.revealPath(folder.path))}
            disabled={!folder.exists}
          >
            Open
          </button>
          <button class="btn btn-danger btn-sm" onclick={() => removeFolder(folder)}>Remove</button>
        </div>
      {:else}
        <p class="empty-copy px-4 py-10">Add a folder to start monitoring it.</p>
      {/each}
    </div>
  </section>

  <DeliveryGate folders={folders.filter((folder) => folder.enabled && folder.exists)} />

  <section>
    <div class="toolbar mb-3 justify-between">
      <div>
        <h2 class="text-base font-semibold text-white">Contract rules</h2>
        <p class="helper-text">Rules flag files that fail a check when they appear or change.</p>
      </div>
      <div class="toolbar">
        <button class="btn" onclick={() => packFile(true)}>Export rules</button>
        <button class="btn" onclick={() => packFile(false)}>Import pack</button>
        <button class="btn btn-primary" onclick={() => (editing = { rule: null })}>New rule</button>
      </div>
    </div>

    <div class="card divide-y divide-slate-800">
      {#if pack}
        <div class="space-y-3 p-4">
          <h2>Preview · {pack.rules.length} new rules</h2>
          {#each pack.folders as source}
            {#if pack.rules.some((r) => r.folderId === source.id)}
              <label>
                {source.path}<select class="input" bind:value={mapping[source.id]}>
                  <option value={0}>Map to watched folder…</option>{#each folders as f}<option value={f.id}>
                      {f.path}
                    </option>{/each}
                </select>
              </label>
            {/if}
          {/each}
          {#each pack.rules as r}<p>
              {r.name} · {r.target} · {describeSpec(r.spec)} · {r.folderId === null
                ? "All folders"
                : folderName(mapping[r.folderId])}
            </p>{/each}
          <button
            class="btn btn-primary"
            disabled={importing || pack.rules.some((r) => r.folderId !== null && !mapping[r.folderId])}
            onclick={importRules}
          >
            Import rules
          </button>
          <button class="btn" disabled={importing} onclick={() => (pack = null)}>Cancel</button>
        </div>
      {/if}
      {#each rules as rule (rule.id)}
        <div class="flex items-center gap-4 px-4 py-3 {rule.enabled ? '' : 'opacity-50'}">
          <input
            type="checkbox"
            class="size-4 shrink-0 accent-indigo-500"
            checked={rule.enabled}
            onchange={() => toggleRule(rule)}
            title={rule.enabled ? "Disable rule" : "Enable rule"}
          />
          <div class="min-w-0 flex-1">
            <div class="flex items-center gap-2">
              <span class="truncate font-medium text-slate-100">{rule.name}</span>
              <span class="badge {severityStyle[rule.severity]}">{rule.severity}</span>
            </div>
            <div class="muted selectable mt-0.5 truncate text-xs">
              {rule.target} · {describeSpec(rule.spec)}{rule.scope ? ` · only ${rule.scope}` : ""} · {folderName(
                rule.folderId,
              )}
            </div>
          </div>
          <button class="btn btn-sm" onclick={() => (editing = { rule })}>Edit</button>
          <button class="btn btn-danger btn-sm" onclick={() => deleteRule(rule)}>Delete</button>
        </div>
      {:else}
        <p class="empty-copy px-4 py-10">Create a rule to choose which files to flag.</p>
      {/each}
    </div>
  </section>
</div>

{#if editing}
  <RuleEditor
    rule={editing.rule}
    {folders}
    onclose={(saved) => {
      app.createRule = false;
      editing = null;
      if (saved) void loadRules();
    }}
  />
{/if}
