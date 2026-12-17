<script lang="ts">
  import { File, Folder } from "@lucide/svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { hierarchy, treemap } from "d3-hierarchy";
  import { app, attempt, toast, type View } from "../lib/store.svelte";
  import { api } from "../lib/api";
  import { formatSize } from "../lib/format";
  import HistorySearch from "./HistorySearch.svelte";
  type Row = {
    folder: number;
    name: string;
    path: string;
    parent: string;
    ext: string | null;
    dir: boolean;
    bytes: number;
    count: number;
    mtime: number;
  };
  const disk = $derived(app.view === "disk");
  const folders = $derived(app.status?.folders.filter((f) => f.enabled) ?? []);
  const folder = $derived(folders.find((f) => f.id === app.folder) ?? folders[0]);
  let history = $state(false),
    count = $state(false),
    age = $state(false);
  let name = $state(""),
    ext = $state(""),
    since = $state(""),
    until = $state("");
  let min = $state<number>(),
    max = $state<number>(),
    offset = $state(0);
  let rows = $state<Row[]>([]),
    selected = $state<Row | null>(null),
    busy = $state(true);
  const limit = $derived(disk ? 200 : 50);
  const parent = $derived(app.location || folder?.path || "");
  const crumbs = $derived([
    folder?.path ?? "",
    ...parent
      .slice(folder?.path.length ?? 0)
      .split("\\")
      .filter(Boolean),
  ]);
  const filters = $derived(
    JSON.stringify({
      folder: disk ? folder?.id : app.folder,
      parent: disk ? parent : null,
      path: disk ? null : app.location,
      name: name.trim(),
      ext: ext.trim().replace(/^\./, "") || null,
      min,
      max,
      since: since ? +new Date(since + "T00:00") : null,
      until: until ? new Date(until + "T00:00").setHours(24) : null,
      count,
    }),
  );
  $effect(() => {
    void filters;
    offset = 0;
    selected = null;
  });
  $effect(() => {
    void app.revision;
    void app.status?.scanning;
    const query = { ...JSON.parse(filters), offset };
    let current = true;
    busy = true;
    const timer = setTimeout(async () => {
      const result = await attempt(() => invoke<Row[]>("search_files", { query }));
      if (current) {
        rows = result ?? [];
        busy = false;
      }
    }, 160);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });
  const page = $derived(rows.slice(0, limit));
  const tiles = $derived.by(() => {
    const root = hierarchy<{ row?: Row; children?: { row: Row }[] }>({ children: page.map((row) => ({ row })) }).sum(
      (d) => (d.row ? Math.max(1, count ? d.row.count : d.row.bytes) : 0),
    );
    return treemap<typeof root.data>().size([920, 325]).paddingInner(3).round(true)(root).children ?? [];
  });
  function color(r: Row) {
    let hue = 0;
    for (const c of r.dir ? "folder" : r.ext || "none") hue = (hue * 31 + c.charCodeAt(0)) % 360;
    if (age) hue = 205 - Math.min(190, (Date.now() - r.mtime) / 86400000);
    return "hsl(" + hue + " 43% 34%)";
  }
  function go(r: Row, view: View) {
    app.folder = r.folder;
    app.location = view === "disk" || view === "search" ? (r.dir ? r.path : r.parent) : "";
    app.createRule = view === "contracts";
    if (view === "search") {
      name = ext = since = until = "";
      min = max = undefined;
    }
    app.view = view;
  }
</script>

{#snippet actions(r: Row)}
  <div class="flex flex-wrap gap-1">
    <button class="btn btn-sm" onclick={() => attempt(() => api.revealPath(r.path))}>Reveal</button>
    <button class="btn btn-sm" onclick={() => attempt(() => invoke("open_file", { path: r.path }))}>Open</button>
    <button
      class="btn btn-sm"
      onclick={() =>
        attempt(async () => {
          await navigator.clipboard.writeText(r.path);
          toast("Path copied");
        })}
    >
      Copy path
    </button>
    <button class="btn btn-sm" onclick={() => go(r, "search")}>Search here</button>
    {#if !disk || r.dir}<button class="btn btn-sm" onclick={() => go(r, "disk")}>
        {disk ? "Drill down" : "Disk"}
      </button>{/if}
    <button class="btn btn-sm" onclick={() => go(r, "duplicates")}>Find duplicates</button>
    <button class="btn btn-sm" onclick={() => go(r, "backup")}>Back up folder</button>
    <button class="btn btn-sm" onclick={() => go(r, "contracts")}>Create rule</button>
  </div>
{/snippet}
<div class="page-content">
  {#if !disk}
    <nav class="segments self-start" aria-label="Search mode">
      <button aria-pressed={!history} onclick={() => (history = false)}>Current files</button>
      <button aria-pressed={history} onclick={() => (history = true)}>Session history</button>
    </nav>
  {/if}
  {#if history}<HistorySearch />
  {:else}
    <div class="toolbar">
      <select
        class="input min-w-0 flex-1"
        aria-label="Watched folder"
        value={disk ? folder?.id : (app.folder ?? "")}
        onchange={(e) => {
          app.folder = +e.currentTarget.value || null;
          app.location = "";
        }}
      >
        {#if !disk}<option value="">All enabled folders</option>{/if}
        {#each folders as f}<option value={f.id}>{f.path}</option>{/each}
      </select>
      <button
        class="btn"
        disabled={app.status?.scanning}
        onclick={() => attempt(() => api.scanFolders(disk ? folder?.id : app.folder))}
      >
        Reconcile
      </button>
    </div>
    {#if disk}
      <div class="flex flex-wrap items-center gap-2">
        {#each crumbs as crumb, i}
          <button
            class="btn btn-sm max-w-full truncate"
            title={crumb}
            onclick={() => (app.location = crumbs.slice(0, i + 1).join("\\"))}
          >
            {crumb} ›
          </button>
        {/each}
        <select class="input ml-auto w-36" aria-label="Rectangle area" bind:value={count}>
          <option value={false}>Bytes</option><option value={true}>File count</option>
        </select>
        <select class="input w-40" aria-label="Color by" bind:value={age}>
          <option value={false}>By extension</option><option value={true}>By age</option>
        </select>
      </div>
      {#if page.length}
        <svg viewBox="0 0 920 325" class="w-full shrink-0" aria-label="Folder contents">
          {#each tiles as t}
            {@const r = t.data.row!}
            {@const w = t.x1 - t.x0}
            {@const h = t.y1 - t.y0}
            <g
              role="button"
              tabindex="0"
              aria-label={r.name}
              onclick={() => (selected = r)}
              ondblclick={() => r.dir && go(r, "disk")}
              onkeydown={(e) => {
                if (e.key === "Enter") selected = r;
              }}
              class="cursor-pointer"
            >
              <title>{r.path} · {formatSize(r.bytes)} · {r.count} files</title>
              <rect
                x={t.x0}
                y={t.y0}
                width={w}
                height={h}
                fill={color(r)}
                rx="4"
                stroke={selected?.path === r.path ? "white" : "none"}
              />
              {#if w > 44 && h > 24}<text x={t.x0 + 7} y={t.y0 + 18} fill="white" font-size="12">
                  {r.name.length > (w - 15) / 8 ? r.name.slice(0, Math.floor((w - 22) / 8)) + "…" : r.name}
                </text>{/if}
              {#if w > 90 && h > 46}<text x={t.x0 + 7} y={t.y0 + 37} fill="white" font-size="11">
                  {count ? r.count + " files" : formatSize(r.bytes)}
                </text>{/if}
            </g>
          {/each}
        </svg>
        <p class="helper-text">
          {age ? "Blue is recent, warmer colors are older." : "Colors group extensions and folders."} Select a tile for actions
          or double-click a folder to explore. Areas reflect this page.
        </p>
      {/if}
    {:else}
      <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <input class="input" placeholder="Name contains" aria-label="File name" bind:value={name} />
        <input class="input col-span-2" placeholder="Path contains" aria-label="Path" bind:value={app.location} />
        <input class="input" placeholder="Extension" aria-label="Extension" bind:value={ext} />
        <label class="label">Modified from<input class="input" type="date" bind:value={since} /></label>
        <label class="label">Through<input class="input" type="date" bind:value={until} /></label>
        <label class="label">Min bytes<input class="input" type="number" min="0" bind:value={min} /></label>
        <label class="label">Max bytes<input class="input" type="number" min="0" bind:value={max} /></label>
      </div>
    {/if}
    {#if selected}<div class="card space-y-2 p-3">
        <p class="selectable break-all">{selected.path} · {formatSize(selected.bytes)} · {selected.count} files</p>
        {@render actions(selected)}
      </div>{/if}
    {#if !page.length}
      <p class="empty-copy">
        {app.status?.scanning
          ? "Indexing…"
          : busy
            ? "Searching…"
            : !folders.length
              ? "Add a watched folder in Folders."
              : "No matching items."}
      </p>
    {:else if !disk}
      <div class="card scroll-panel divide-y divide-slate-800">
        {#each page as r}
          <button
            class="result-row flex w-full items-center gap-3 px-4 py-2 text-left"
            aria-pressed={selected?.path === r.path}
            onclick={() => (selected = selected === r ? null : r)}
          >
            {#if r.dir}<Folder class="text-indigo-500" size={18} />{:else}<File class="muted" size={18} />{/if}
            <span class="min-w-0 flex-1">
              <strong class="block truncate">{r.name}</strong><span class="muted block truncate text-xs">
                {r.parent}
              </span>
            </span>
            <span>{formatSize(r.bytes)}</span><span class="muted text-xs">
              {new Date(r.mtime).toLocaleDateString()}
            </span>
          </button>
        {/each}
      </div>
    {/if}
    <div class="flex items-center justify-end gap-3 text-xs">
      {busy ? "Loading…" : page.length ? String(offset + 1) + " – " + (offset + page.length) : ""}
      <button
        class="btn btn-sm"
        disabled={!offset}
        onclick={() => {
          offset -= limit;
          selected = null;
        }}
      >
        Previous
      </button>
      <button
        class="btn btn-sm"
        disabled={rows.length <= limit}
        onclick={() => {
          offset += limit;
          selected = null;
        }}
      >
        Next
      </button>
    </div>
  {/if}
</div>
