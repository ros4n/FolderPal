<script lang="ts">
  import { api, type DeliveryPlan, type FolderInfo } from "../lib/api";
  import { askConfirm } from "../lib/confirm.svelte";
  import { attempt, toast } from "../lib/store.svelte";

  let { folders }: { folders: FolderInfo[] } = $props();
  let picked = $state<number | undefined>(undefined);
  const folderId = $derived(folders.some((folder) => folder.id === picked) ? picked : folders[0]?.id);
  let result = $state<{ folderId: number; plan: DeliveryPlan } | null>(null);
  let busy = $state(false);
  const plan = $derived(result?.folderId === folderId ? result?.plan : null);

  async function check() {
    if (folderId === undefined) return;
    const id = folderId;
    busy = true;
    result = null;
    const next = await attempt(() => api.deliveryPlan(id));
    if (next) result = { folderId: id, plan: next };
    busy = false;
  }

  async function change(undo: boolean) {
    if (folderId === undefined || !plan) return;
    const id = folderId;
    const token = plan.token;
    const confirmed = await askConfirm({
      title: undo ? "Undo latest delivery fixes" : "Apply delivery fixes",
      message: undo ? "Restore the original filenames and quarantined files. Undo stops if a destination is occupied."
        : "Apply the listed renames and move flagged files into FolderPal quarantine. Close other tools that write to the folder.",
      confirmLabel: undo ? "Undo fixes" : "Apply fixes",
      tone: "danger",
    });
    if (!confirmed) return;
    busy = true;
    await attempt(async () => {
      if (undo) await api.deliveryUndo(id);
      else await api.deliveryApply(id, token);
      toast(undo ? "Delivery fixes undone" : "Delivery fixes applied");
    });
    await check();
  }

  async function arm() {
    if (folderId === undefined) return;
    const id = folderId;
    const confirmed = await askConfirm({
      title: "Plant a safety canary",
      message: "This creates FolderPal Safety Canary.txt in the selected watched folder. Leave it in place while monitoring and exclude it from your delivery.",
      confirmLabel: "Plant canary",
    });
    if (!confirmed) return;
    await attempt(async () => {
      await api.plantCanary(id);
      toast("Canary armed");
    });
  }
</script>

<section>
  <h2 class="mb-1 text-base font-semibold text-white">Delivery gate</h2>
  <p class="helper-text mb-3">Check an enabled folder against its contract before sending it.</p>
  <div class="card space-y-3 p-4">
    <div class="flex flex-wrap items-center gap-2">
      <select class="input max-w-full" aria-label="Delivery folder" value={folderId} onchange={(e) => picked = Number(e.currentTarget.value)} disabled={busy || !folders.length}>
        {#each folders as folder (folder.id)}<option value={folder.id}>{folder.path}</option>{/each}
      </select>
      <button class="btn btn-primary" disabled={busy || folderId === undefined} onclick={check}>{busy ? "Working…" : "Run delivery check"}</button>
      <button class="btn" disabled={busy || folderId === undefined} onclick={arm}>Plant canary</button>
    </div>
    {#if plan}
      {#if plan.violations.length}
        <p class="text-sm font-medium text-rose-200">Failed · {plan.violations.length} rule violations</p>
        <ul class="max-h-32 overflow-auto break-all text-xs text-slate-300">
          {#each plan.violations as item (item.id)}<li class="py-1">{item.path} · {item.message}</li>{/each}
        </ul>
      {:else if plan.unverifiedDuplicates}
        <p class="text-sm font-medium text-amber-200">Incomplete · duplicate check skipped {plan.unverifiedDuplicates} files</p>
      {:else}
        <p class="text-sm font-medium text-emerald-200">Passed · all applicable rules satisfied</p>
      {/if}
      {#if plan.fixes.length}
        <h3 class="text-sm font-medium">Proposed fixes</h3>
        <ul class="max-h-32 overflow-auto break-all text-xs text-slate-300">
          {#each plan.fixes as fix (fix.source)}<li class="py-1">{fix.source} → {fix.destination ?? "FolderPal quarantine"}</li>{/each}
        </ul>
        <button class="btn btn-primary" disabled={busy} onclick={() => change(false)}>Apply listed fixes</button>
      {:else if plan.violations.length}
        <p class="helper-text">The listed violations require manual fixes.</p>
      {/if}
      {#if plan.undoAvailable}<button class="btn" disabled={busy} onclick={() => change(true)}>Undo latest fixes</button>{/if}
    {/if}
  </div>
</section>
