<script lang="ts">
  import { confirmState, settleConfirm } from "../lib/confirm.svelte";

  let okButton = $state<HTMLButtonElement | null>(null);
  const pending = $derived(confirmState.pending);

  $effect(() => {
    if (pending) okButton?.focus();
  });
</script>

<svelte:window
  onkeydown={(event) => {
    if (!pending) return;
    if (event.key === "Escape") {
      event.preventDefault();
      settleConfirm(false);
    }
  }}
/>

{#if pending}
  <div
    class="confirm-layer"
    role="presentation"
    onpointerdown={(event) => {
      if (event.target === event.currentTarget) settleConfirm(false);
    }}
  >
    <div class="confirm-card" role="alertdialog" aria-modal="true" aria-labelledby="confirm-title">
      <h3 id="confirm-title">{pending.options.title}</h3>
      {#if pending.options.message}
        <p>{pending.options.message}</p>
      {/if}
      <div class="confirm-actions">
        <button type="button" class="confirm-cancel" onclick={() => settleConfirm(false)}>
          {pending.options.cancelLabel ?? "Cancel"}
        </button>
        <button
          type="button"
          class="confirm-ok"
          class:danger={pending.options.tone === "danger"}
          bind:this={okButton}
          onclick={() => settleConfirm(true)}
        >
          {pending.options.confirmLabel ?? "Confirm"}
        </button>
      </div>
    </div>
  </div>
{/if}
