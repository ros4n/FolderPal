<script lang="ts">
  import { save } from "@tauri-apps/plugin-dialog";
  import { api, EVENT_KINDS, type EventKind, type FileEvent, type Session, type SessionStats } from "../lib/api";
  import EventList from "../components/EventList.svelte";
  import SessionTools from "../components/SessionTools.svelte";
  import SessionReplay from "../components/SessionReplay.svelte";
  import { askConfirm } from "../lib/confirm.svelte";
  import { formatDateTime, formatDuration, formatSize } from "../lib/format";
  import { app, attempt, toast } from "../lib/store.svelte";

  let sessions = $state<Session[]>([]);
  let stats = $state<SessionStats | null>(null);
  let events = $state<FileEvent[]>([]);
  let kinds = $state<EventKind[]>([]);
  let query = $state("");

  const selected = $derived(sessions.find((s) => s.id === app.selectedSessionId) ?? null);
  // Only the selected session's own events should trigger a reload of its details.
  const newestEvent = $derived(app.live.find((e) => e.sessionId === app.selectedSessionId)?.id);

  $effect(() => {
    void app.sessionsVersion;
    void attempt(api.listSessions).then((list) => {
      if (!list) return;
      sessions = list;
      if (!list.some((s) => s.id === app.selectedSessionId)) app.selectedSessionId = list[0]?.id ?? null;
    });
  });

  $effect(() => {
    const id = app.selectedSessionId;
    const [wantedKinds, text] = [[...kinds], query];
    void newestEvent;
    if (id === null) {
      stats = null;
      events = [];
      return;
    }
    let cancelled = false;
    const timer = setTimeout(async () => {
      const [nextStats, nextEvents] = await Promise.all([
        attempt(() => api.sessionStats(id)),
        attempt(() => api.sessionEvents(id, wantedKinds, text || null, 1000)),
      ]);
      if (cancelled) return;
      if (nextStats) stats = nextStats;
      if (nextEvents) events = nextEvents;
    }, 150);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  function select(id: number) {
    if (app.selectedSessionId === id) return;
    stats = null;
    events = [];
    app.selectedSessionId = id;
    kinds = [];
    query = "";
  }

  function toggleKind(kind: EventKind) {
    kinds = kinds.includes(kind) ? kinds.filter((k) => k !== kind) : [...kinds, kind];
  }

  async function exportAs(format: "json" | "csv") {
    if (!selected) return;
    const safeName = selected.name.replace(/[\\/:*?"<>|]+/g, "_");
    const path = await save({
      defaultPath: `${safeName}.${format}`,
      filters: [{ name: format.toUpperCase(), extensions: [format] }],
    });
    if (!path) return;
    const written = await attempt(() => api.exportSession(selected.id, path, format));
    if (written !== undefined) toast(`Exported ${written} events`);
  }

  async function remove() {
    if (!selected) return;
    const ok = await askConfirm({
      title: "Delete session",
      message: `Delete "${selected.name}", its ${selected.eventCount} recorded events, and any saved rollback snapshots?`,
      confirmLabel: "Delete",
      tone: "danger",
    });
    if (ok) await attempt(() => api.deleteSession(selected.id));
  }
</script>

<div class="card history-layout overflow-hidden">
  <aside class="history-list">
    <h2 class="px-4 pt-5 pb-3 text-base font-semibold text-white">Sessions</h2>
    <div class="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
      {#each sessions as session (session.id)}
        <button
          class="mb-1 block w-full cursor-pointer rounded-lg px-3 py-2 text-left {session.id === app.selectedSessionId
            ? 'bg-indigo-600/25 ring-1 ring-indigo-500/50'
            : 'hover:bg-slate-800/60'}"
          onclick={() => select(session.id)}
        >
          <div class="flex items-center gap-2">
            {#if session.endedAt === null}
              <span class="size-2 shrink-0 animate-pulse rounded-full bg-emerald-400"></span>
            {/if}
            <span class="truncate font-medium text-slate-100">{session.name}</span>
          </div>
          <div class="muted mt-0.5 text-xs">
            {formatDateTime(session.startedAt)} · {session.eventCount} event{session.eventCount === 1 ? "" : "s"}
          </div>
        </button>
      {:else}
        <p class="empty-copy px-3 py-8">Start a session from the timer or system tray.</p>
      {/each}
    </div>
  </aside>

  <section class="flex min-h-0 min-w-0 flex-1 flex-col">
    {#if selected}
      <header class="history-heading">
        <div class="history-title">
          <div class="min-w-0">
            <h2 class="selectable text-lg font-semibold text-white">{selected.name}</h2>
            <p class="muted selectable text-sm">
              {formatDateTime(selected.startedAt)} · {selected.endedAt === null ? "In progress" : formatDuration(selected.endedAt - selected.startedAt)}
            </p>
            {#if selected.note}<p class="muted selectable mt-1 text-sm">{selected.note}</p>{/if}
          </div>
          <details class="history-menu">
            <summary class="btn btn-sm">Actions</summary>
            <div class="history-popover">
              <button onclick={() => exportAs("csv")}>Export CSV</button>
              <button onclick={() => exportAs("json")}>Export JSON</button>
              <button class="text-rose-300" onclick={remove} disabled={selected.endedAt === null}>Delete session</button>
            </div>
          </details>
        </div>
        <div class="history-tools">
          <input class="input" type="search" aria-label="Search this session" bind:value={query} placeholder="Search files in this session" />
          <details class="history-menu">
            <summary class="btn btn-sm">Filter{#if kinds.length} ({kinds.length}){/if}</summary>
            <div class="history-popover">
              {#each EVENT_KINDS as kind}
                <label class="capitalize"><input type="checkbox" checked={kinds.includes(kind)} onchange={() => toggleKind(kind)} /> {kind} <span class="muted ml-auto">{stats?.byKind[kind] ?? 0}</span></label>
              {/each}
              {#if kinds.length}<button onclick={() => kinds = []}>Clear filters</button>{/if}
            </div>
          </details>
        </div>
        {#if stats}
          <p class="muted text-xs">{stats.distinctFiles} file{stats.distinctFiles === 1 ? "" : "s"} changed · {formatSize(stats.totalBytes)} touched</p>
        {/if}
      </header>
      <div class="min-h-0 flex-1 overflow-y-auto">
        {#if selected.endedAt !== null}
          {#key selected.id}
            {#if app.pro?.active}
              <SessionTools session={selected} />
              <SessionReplay session={selected} />
            {:else}
              <div class="toolbar border-b border-slate-800 px-4 py-3">
                <p class="muted mr-auto text-xs">Replay, rollback and signed reports are included in Pro.</p>
                <button class="btn btn-sm" onclick={()=>app.view="settings"}>View Pro</button>
              </div>
            {/if}
          {/key}
        {/if}
        <EventList
          {events}
          dated
          empty={query || kinds.length ? "No events match these filters." : "No file changes recorded in this session."}
        />
      </div>
    {:else}
      <p class="empty-copy m-auto">Select a session to view its file activity.</p>
    {/if}
  </section>
</div>
