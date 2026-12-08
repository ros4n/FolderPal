<script lang="ts">
  import { api, type Violation } from "../lib/api";
  import EventList from "../components/EventList.svelte";
  import { formatDateTime, formatDuration, severityStyle } from "../lib/format";
  import { app, attempt, openSession, refreshStatus } from "../lib/store.svelte";

  let name = $state("");
  let note = $state("");
  let now = $state(Date.now());
  let busy = $state(false);
  let violations = $state<Violation[]>([]);

  const session = $derived(app.status?.activeSession ?? null);
  const folders = $derived(app.status?.folders ?? []);
  const watching = $derived(folders.filter((f) => f.source !== "off" && f.exists).length);
  const feed = $derived(session ? app.live.filter((e) => e.sessionId === session.id).slice(0, 60) : []);

  $effect(() => {
    if (!session) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  // Seed the feed with what the running session recorded before this window opened.
  $effect(() => {
    const id = session?.id;
    if (id === undefined || app.live.some((e) => e.sessionId === id)) return;
    void attempt(() => api.sessionEvents(id, [], null, 60)).then((events) => {
      if (events && !app.live.some((e) => e.sessionId === id)) app.live.push(...events);
    });
  });

  $effect(() => {
    void app.violationsVersion;
    void attempt(() => api.listViolations("active", null, 6)).then((list) => {
      if (list) violations = list;
    });
  });

  async function start(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    const started = await attempt(() => api.startSession(name, note));
    busy = false;
    if (started) {
      name = "";
      note = "";
      await refreshStatus();
    }
  }

  async function stop() {
    busy = true;
    await attempt(api.stopSession);
    busy = false;
    await refreshStatus();
  }
</script>

<div class="flex h-full flex-col gap-4 p-6">
  <div class="grid grid-cols-3 gap-4">
    <section class="card col-span-2 p-5">
      {#if session}
        <div class="flex items-start justify-between gap-4">
          <div class="min-w-0">
            <div class="flex items-center gap-2 text-xs font-semibold tracking-wide text-emerald-300 uppercase">
              <span class="size-2 animate-pulse rounded-full bg-emerald-400"></span> Session running
            </div>
            <h2 class="selectable mt-1 truncate text-xl font-semibold text-white">{session.name}</h2>
            <p class="muted mt-0.5 truncate">
              Started {formatDateTime(session.startedAt)}{session.note ? ` · ${session.note}` : ""}
            </p>
          </div>
          <div class="flex shrink-0 gap-2">
            <button class="btn" onclick={() => openSession(session.id)}>Details</button>
            <button class="btn btn-danger" onclick={stop} disabled={busy}>Stop session</button>
          </div>
        </div>
        <div class="mt-4 flex gap-8">
          <div>
            <div class="font-mono text-2xl text-white">{formatDuration(now - session.startedAt)}</div>
            <div class="muted text-xs">elapsed</div>
          </div>
          <div>
            <div class="font-mono text-2xl text-white">{session.eventCount}</div>
            <div class="muted text-xs">file events</div>
          </div>
        </div>
      {:else}
        <h2 class="text-base font-semibold text-white">Start a work session</h2>
        <p class="muted mt-0.5">
          While a session runs, every file created, modified, downloaded, renamed, moved or deleted in your watched
          folders is recorded.
        </p>
        <form class="mt-4 flex gap-2" onsubmit={start}>
          <input class="input flex-1" bind:value={name} placeholder="Session name (optional)" />
          <input class="input flex-1" bind:value={note} placeholder="Note (optional)" />
          <button class="btn btn-primary shrink-0" disabled={busy || watching === 0}>Start session</button>
        </form>
        {#if watching === 0}
          <p class="mt-2 text-xs text-amber-300">
            Add a folder to watch first —
            <button class="cursor-pointer underline" onclick={() => (app.view = "contracts")}>open Folders &amp; rules</button>.
          </p>
        {/if}
      {/if}
    </section>

    <section class="grid grid-rows-2 gap-4">
      <button class="card cursor-pointer px-5 py-3 text-left hover:border-slate-700" onclick={() => (app.view = "contracts")}>
        <div class="text-2xl font-semibold text-white">{watching}</div>
        <div class="muted text-xs">
          folder{watching === 1 ? "" : "s"} watched{app.status?.scanning ? " · scanning…" : ""}
        </div>
      </button>
      <button class="card cursor-pointer px-5 py-3 text-left hover:border-slate-700" onclick={() => (app.view = "violations")}>
        <div class="text-2xl font-semibold {app.status?.activeViolations ? 'text-amber-300' : 'text-emerald-300'}">
          {app.status?.activeViolations ?? 0}
        </div>
        <div class="muted text-xs">open contract violations</div>
      </button>
    </section>
  </div>

  {#each app.status?.monitorNotes ?? [] as monitorNote}
    <p class="selectable rounded-lg border border-slate-800 bg-slate-900/60 px-4 py-2 text-xs text-slate-400">{monitorNote}</p>
  {/each}

  <div class="grid min-h-0 flex-1 grid-cols-5 gap-4">
    <section class="card col-span-3 flex min-h-0 flex-col">
      <h3 class="border-b border-slate-800 px-4 py-2.5 font-semibold text-white">Live activity</h3>
      <div class="min-h-0 flex-1 overflow-y-auto">
        <EventList
          events={feed}
          empty={session ? "Nothing yet. Changes in watched folders appear here as they happen." : "Start a session to record file activity."}
        />
      </div>
    </section>

    <section class="card col-span-2 flex min-h-0 flex-col">
      <h3 class="border-b border-slate-800 px-4 py-2.5 font-semibold text-white">Latest violations</h3>
      <div class="min-h-0 flex-1 overflow-y-auto">
        {#each violations as violation (violation.id)}
          <button
            class="block w-full cursor-pointer border-b border-slate-800/70 px-4 py-2 text-left hover:bg-slate-800/40"
            onclick={() => (app.view = "violations")}
          >
            <div class="flex items-center gap-2">
              <span class="badge {severityStyle[violation.severity]}">{violation.severity}</span>
              <span class="truncate font-medium text-slate-100">{violation.fileName}</span>
            </div>
            <div class="muted mt-0.5 truncate text-xs">{violation.message}</div>
          </button>
        {:else}
          <p class="muted px-4 py-10 text-center">Every watched folder honours its contract.</p>
        {/each}
      </div>
    </section>
  </div>
</div>
