<script lang="ts">
  import { api, type FileEvent, type Session } from "../lib/api";
  import { formatDuration } from "../lib/format";
  import { app, attempt } from "../lib/store.svelte";

  let { session }: { session: Session } = $props();
  let events = $state<FileEvent[]>([]);
  let cursor = $state(0);
  let playing = $state(false);
  let loading = $state(false);
  let loaded = $state(false);
  const event = $derived(events[cursor]);
  const trail = $derived(events.slice(Math.max(0, cursor - 4), cursor + 1).reverse());

  async function load() {
    if (!app.pro?.active || loaded || loading) return;
    loading = true;
    const id = session.id;
    const result = await attempt(async () => {
      const all: FileEvent[] = [];
      for (let offset = 0; offset < 10_000; offset += 1000) {
        const page = await api.replayEvents(id, offset);
        all.push(...page);
        if (page.length < 1000) break;
      }
      return all.reverse();
    });
    if (result) {
      events = result;
      loaded = true;
    }
    loading = false;
  }

  $effect(() => {
    if (!playing) return;
    const timer = setInterval(() => {
      if (cursor + 1 < events.length) cursor++;
      else playing = false;
    }, 440);
    return () => clearInterval(timer);
  });

  function play() {
    if (playing) playing = false;
    else {
      if (cursor === events.length - 1) cursor = 0;
      playing = true;
    }
  }
</script>

<details class="mx-4 mb-2 rounded-lg border border-slate-700 p-3" ontoggle={(e) => {
  if (e.currentTarget.open) void load();
  else playing = false;
}}>
  <summary class="cursor-pointer text-sm">Session replay{#if !app.pro?.active} · Pro{/if}</summary>
  {#if !app.pro?.active}
    <p class="muted mt-2 text-sm">Activate FolderPal Pro in Settings to play this session.</p>
  {:else if loading}
    <p class="muted mt-2 text-sm">Loading replay…</p>
  {:else if event}
    <div class="mt-3 flex items-center gap-3">
      <button class="btn btn-sm" onclick={play} disabled={events.length < 2}>{playing ? "Pause" : "Play"}</button>
      <input class="min-w-0 flex-1" aria-label="Replay position" type="range" min="0" max={events.length - 1} bind:value={cursor} />
      <span class="muted text-xs">{cursor + 1} / {events.length} · +{formatDuration(Math.max(0, event.occurredAt - session.startedAt))}</span>
    </div>
    <ul class="mt-2 space-y-1">
      {#each trail as item (item.id)}
        <li class="truncate rounded px-2 py-1 text-xs {item.id === event.id ? 'bg-indigo-950 text-indigo-100' : 'text-slate-400'}" title={item.path}>
          <strong class="capitalize">{item.kind}</strong> · {item.oldPath ? item.oldPath + " → " : ""}{item.path}
        </li>
      {/each}
    </ul>
    {#if session.eventCount > events.length}<p class="muted text-xs">Showing the most recent 10,000 events.</p>{/if}
  {:else if loaded}
    <p class="muted mt-2 text-sm">No recorded changes to replay.</p>
  {/if}
</details>
