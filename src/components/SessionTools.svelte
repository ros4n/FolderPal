<script lang="ts">
  import { open, save } from "@tauri-apps/plugin-dialog";
  import { api, type RollbackPreview, type Session } from "../lib/api";
  import { askConfirm } from "../lib/confirm.svelte";
  import { app, attempt, toast } from "../lib/store.svelte";

  let { session }: { session: Session } = $props();
  let busy = $state(false);
  let preview = $state<{ undo: boolean; plan: RollbackPreview } | null>(null);
  let brand = $state("");
  let template = $state<"midnight" | "forest" | "graphite">("midnight");
  let fingerprint = $state("");

  async function load(undo: boolean) {
    busy = true;
    preview = null;
    await attempt(async () => {
      const plan = await api.rollbackPreview(session.id, undo);
      if (plan) preview = { undo, plan };
      else toast(undo ? "No prior rollback to undo" : "This session has no baseline snapshot");
    });
    busy = false;
  }

  async function restore() {
    const pending = preview;
    if (!pending) return;
    const confirmed = await askConfirm({
      title: pending.undo ? "Undo rollback" : "Restore session baseline",
      message: "This replaces the listed file contents and removes listed additions, including changes made after the session. Stop other tools that write to these folders before continuing.",
      confirmLabel: "Restore",
      tone: "danger",
    });
    if (!confirmed) return;
    busy = true;
    preview = null;
    await attempt(async () => {
      await api.rollbackApply(session.id, pending.undo, pending.plan.token);
      toast(pending.undo ? "Rollback undone" : "Session baseline restored");
    });
    busy = false;
  }

  async function exportReport() {
    busy = true;
    fingerprint = "";
    await attempt(async () => {
      const files = await open({ multiple: true, title: "Select the files you delivered" });
      if (!files?.length) return;
      const path = await save({ defaultPath: "delivery-report.pdf", filters: [{ name: "PDF", extensions: ["pdf"] }] });
      if (!path) return;
      fingerprint = await api.exportDeliveryReport(session.id, path, Array.isArray(files) ? files : [files], brand, template);
      toast("PDF and signed manifest saved");
    });
    busy = false;
  }

</script>

<div class="flex flex-wrap items-center gap-2 px-4 py-2">
  <button class="btn btn-sm" disabled={busy} onclick={() => load(false)}>Preview rollback</button>
  <button class="btn btn-sm" disabled={busy} onclick={() => load(true)}>Preview undo</button>
  <details>
    <summary class="btn btn-sm">Delivery report</summary>
    <div class="mt-2 flex flex-wrap items-center gap-2">
      {#if app.pro?.active}
        <input class="input" aria-label="Report brand name" placeholder="Brand name (optional)" bind:value={brand} maxlength="80" />
        <select class="input" aria-label="Report template" bind:value={template}>
          <option value="midnight">Midnight</option>
          <option value="forest">Forest</option>
          <option value="graphite">Graphite</option>
        </select>
      {/if}
      <button class="btn btn-sm" disabled={busy} onclick={exportReport}>Export signed PDF</button>
    </div>
  </details>
  {#if busy}<span class="muted text-xs" role="status">Working…</span>{/if}
</div>
{#if fingerprint}
  <p class="selectable break-all px-4 pb-3 text-xs">Signer fingerprint {fingerprint}. Compare it with the signer’s trusted fingerprint.</p>
{/if}
{#if preview}
  <section class="mx-4 mb-2 rounded-lg border border-slate-700 p-3" aria-label="Rollback preview">
    <p class="text-sm">{preview.plan.restore.length} paths to restore · {preview.plan.remove.length} additions or conflicts to remove</p>
    <p class="muted text-xs">Ignored files stay in place. This restores file contents and folder structure within the snapshot scope.</p>
    {#if preview.plan.restore.length || preview.plan.remove.length}
      <ul class="my-2 max-h-28 overflow-auto break-all text-xs">
        {#each preview.plan.restore as path}<li>Restore {path}</li>{/each}
        {#each preview.plan.remove as path}<li>Remove {path}</li>{/each}
      </ul>
      <button class="btn btn-danger btn-sm" disabled={busy} onclick={restore}>{preview.undo ? "Undo rollback" : "Restore baseline"}</button>
    {/if}
    <button class="btn btn-sm" onclick={() => preview = null}>Close preview</button>
  </section>
{/if}
