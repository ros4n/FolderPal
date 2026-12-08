<script lang="ts">
  import { api, type FileEvent, type SearchHit } from "../lib/api";
  import { formatDateTime, formatSize, formatTime, kindStyle, parentOf } from "../lib/format";
  import { attempt, openSession } from "../lib/store.svelte";

  interface Props {
    events: (FileEvent | SearchHit)[];
    empty: string;
    /** Show the full date instead of only the time of day. */
    dated?: boolean;
  }

  let { events, empty, dated = false }: Props = $props();
</script>

{#if events.length === 0}
  <p class="empty-copy px-4 py-10">{empty}</p>
{:else}
  <ul class="divide-y divide-slate-800/70">
    {#each events as event (event.id)}
      <li class="group flex items-center gap-3 px-4 py-2 hover:bg-slate-800/40">
        <span class="badge w-24 shrink-0 justify-center {kindStyle[event.kind]}">{event.kind}</span>
        <div class="min-w-0 flex-1">
          <div class="selectable truncate font-medium text-slate-100" title={event.path}>
            {event.fileName}{event.isDir ? "\\" : ""}
          </div>
          <div class="muted selectable truncate text-xs" title={event.oldPath ?? event.path}>
            {#if event.oldPath}
              from {event.kind === "renamed" ? event.oldPath.slice(event.oldPath.lastIndexOf("\\") + 1) : event.oldPath}
              · in {parentOf(event.path)}
            {:else}
              {parentOf(event.path)}
            {/if}
          </div>
        </div>
        {#if "sessionName" in event}
          <button class="btn btn-ghost btn-sm max-w-40 shrink-0 truncate" onclick={() => openSession(event.sessionId)}>
            {event.sessionName}
          </button>
        {/if}
        <span class="muted w-16 shrink-0 text-right text-xs">{formatSize(event.size)}</span>
        <span class="muted shrink-0 text-right font-mono text-xs" title={event.hash ? `BLAKE3 ${event.hash}` : ""}>
          {dated ? formatDateTime(event.occurredAt) : formatTime(event.occurredAt)}
        </span>
        <button
          class="btn btn-ghost btn-sm shrink-0 opacity-0 group-hover:opacity-100 focus:opacity-100"
          onclick={() => attempt(() => api.revealPath(event.path))}
        >
          Show
        </button>
      </li>
    {/each}
  </ul>
{/if}
