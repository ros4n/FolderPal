<script lang="ts">
  import { api, type Violation, type ViolationStatus } from "../lib/api";
  import { formatDateTime, parentOf, severityStyle } from "../lib/format";
  import { app, attempt } from "../lib/store.svelte";

  const tabs: { id: ViolationStatus; label: string }[] = [
    { id: "active", label: "Open" },
    { id: "dismissed", label: "Dismissed" },
    { id: "resolved", label: "Resolved" },
  ];

  let status = $state<ViolationStatus>("active");
  let folderId = $state<number | null>(null);
  let violations = $state<Violation[]>([]);

  const folders = $derived(app.status?.folders ?? []);

  $effect(() => {
    const [wantedStatus, wantedFolder] = [status, folderId];
    void app.violationsVersion;
    void attempt(() => api.listViolations(wantedStatus, wantedFolder)).then((list) => {
      if (list && status === wantedStatus && folderId === wantedFolder) violations = list;
    });
  });

  const emptyText: Record<ViolationStatus, string> = {
    active: "No open violations. Every watched folder honours its contract.",
    dismissed: "Nothing dismissed.",
    resolved: "No resolved violations in the history.",
  };
</script>

<div class="flex h-full flex-col">
  <header class="flex flex-wrap items-center gap-3 border-b border-slate-800 px-6 py-4">
    <h2 class="mr-2 text-base font-semibold text-white">Violations</h2>
    <div class="flex rounded-lg border border-slate-800 bg-slate-900 p-0.5">
      {#each tabs as tab}
        <button
          class="cursor-pointer rounded-md px-3 py-1 font-medium {status === tab.id ? 'bg-slate-700 text-white' : 'text-slate-400 hover:text-slate-200'}"
          onclick={() => (status = tab.id)}
        >
          {tab.label}
          {#if tab.id === "active" && app.status?.activeViolations}
            <span class="ml-1 text-amber-300">{app.status.activeViolations}</span>
          {/if}
        </button>
      {/each}
    </div>
    <select class="input ml-auto w-full max-w-72" bind:value={folderId}>
      <option value={null}>All folders</option>
      {#each folders as folder}
        <option value={folder.id}>{folder.path}</option>
      {/each}
    </select>
    {#if status === "resolved"}
      <button class="btn btn-sm" onclick={() => attempt(api.clearResolvedViolations)} disabled={violations.length === 0}>
        Clear history
      </button>
    {/if}
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto">
    {#each violations as violation (violation.id)}
      <div class="group flex flex-wrap items-center gap-3 border-b border-slate-800/70 px-6 py-2.5 hover:bg-slate-800/40">
        <span class="badge w-20 shrink-0 justify-center {severityStyle[violation.severity]}">{violation.severity}</span>
        <div class="min-w-0 flex-1">
          <div class="flex items-baseline gap-2">
            <span class="selectable truncate font-medium text-slate-100" title={violation.path}>{violation.fileName}</span>
            <span class="muted shrink-0 text-xs">{violation.ruleName}</span>
          </div>
          <div class="selectable truncate text-xs text-slate-300">{violation.message}</div>
          <div class="muted selectable truncate text-xs">{parentOf(violation.path)}</div>
        </div>
        <div class="muted shrink-0 text-right font-mono text-xs">
          <div>{formatDateTime(violation.detectedAt)}</div>
          {#if violation.resolvedAt}
            <div class="text-emerald-300">fixed {formatDateTime(violation.resolvedAt)}</div>
          {/if}
        </div>
        {#if violation.resolvedAt === null}
          <button class="btn btn-sm shrink-0" onclick={() => attempt(() => api.revealPath(violation.path))}>Show</button>
          <button
            class="btn btn-sm shrink-0"
            onclick={() => attempt(() => api.dismissViolation(violation.id, !violation.dismissed))}
          >
            {violation.dismissed ? "Restore" : "Dismiss"}
          </button>
        {/if}
      </div>
    {:else}
      <p class="empty-copy px-6 py-16">{emptyText[status]}</p>
    {/each}
  </div>
</div>
