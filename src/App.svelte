<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { onMount } from "svelte";
  import { currentMonitor, getCurrentWindow, primaryMonitor } from "@tauri-apps/api/window";
  import { LogicalSize, PhysicalPosition } from "@tauri-apps/api/dpi";
  import { app, init, attempt, type View } from "./lib/store.svelte";
  import { api } from "./lib/api";
  import { formatDuration } from "./lib/format";
  import { placements, type Placement } from "./lib/placement";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";
  import PinWheel from "./components/PinWheel.svelte";
  import Contracts from "./views/Contracts.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { askConfirm } from "./lib/confirm.svelte";
  import { refreshStatus } from "./lib/store.svelte";
  import Backup from "./views/Backup.svelte";
  import Duplicates from "./views/Duplicates.svelte";
  import Search from "./views/Search.svelte";
  import Sessions from "./views/Sessions.svelte";
  import Settings from "./views/Settings.svelte";
  import Violations from "./views/Violations.svelte";

  let compact = $state(true);
  const placementKey = "folderpal.pin.placement";
  let placement = $state<Placement | null>(null);
  let wheelOpen = $state(false);
  let wheelOrigin = $state<{ x: number; y: number } | null>(null);
  let moving = $state(false);
  let clickThrough = $state(false);
  let pinned = $state(true);
  let busy = $state(false);
  let now = $state(Date.now());
  let resizing = false;
  let name = $state("");
  let protect = $state(false);
  const folders = $derived(app.status?.folders.filter((folder) => folder.enabled) ?? []);
  const session = $derived(app.status?.activeSession);
  const nav: { id: View; label: string }[] = [
    { id: "sessions", label: "History" },
    { id: "contracts", label: "Folders" },
    { id: "violations", label: "Alerts" },
    { id: "search", label: "Search" },
    { id: "disk", label: "Disk" },
    { id: "duplicates", label: "Duplicates" },
    { id: "backup", label: "Backup" },
    { id: "settings", label: "Settings" },
  ];
  onMount(() => {
    const ready = init();
    const actions = listen(
      "launch-action",
      () =>
        void attempt(async () => {
          await ready;
          await launch();
        }),
    );
    void attempt(async () => {
      await ready;
      await actions;
      await launch();
    });
    const stopListening = listen("toggle-workspace", toggleWorkspace).catch((error) => {
      console.error("Could not listen for the workspace shortcut", error);
    });
    const saved = placements.find((option) => option === localStorage.getItem(placementKey));
    placement = saved ?? "Bottom right";
    void attempt(() => moveTo(placement ?? "Bottom right", false));
    return () => {
      void actions.then((stop) => stop());
      void stopListening.then((stop) => stop?.());
    };
  });

  async function launch() {
    const link = await invoke<{
      path: string;
      directory: string;
      action: "rules" | "search" | "duplicates" | "backup";
    } | null>("take_launch_action");
    if (!link) return;
    await refreshStatus();
    if (clickThrough) {
      await getCurrentWindow().setIgnoreCursorEvents(false);
      clickThrough=false;
    }
    const dir = link.directory.toLowerCase();
    let folder = app.status?.folders.find(
      (f) => dir === f.path.toLowerCase() || dir.startsWith(f.path.toLowerCase().replace(/\\$/, "") + "\\"),
    );
    if (!folder?.enabled || (!folder.recursive && dir !== folder.path.toLowerCase())) {
      while (moving || resizing) await new Promise(resolve=>setTimeout(resolve,20));
      await resize("contracts");
      if (
        !(await askConfirm({
          title: folder ? "Enable recursive monitoring?" : "Add watched folder?",
          message: folder?.path ?? link.directory,
          confirmLabel: "Watch folder",
        }))
      )
        return;
      if (folder) await api.updateFolder(folder.id, true, true);
      else await api.addFolder(link.directory, true);
      await refreshStatus();
      folder = app.status?.folders.find((f) => f.id === folder?.id || f.path.toLowerCase() === dir);
    }
    app.folder = folder?.id ?? null;
    app.location = link.action === "search" ? link.path : "";
    app.createRule = link.action === "rules";
    app.revision++;
    while (moving || resizing) await new Promise((resolve) => setTimeout(resolve, 20));
    await resize(link.action === "rules" ? "contracts" : link.action);
  }

  async function toggleWorkspace() {
    if (clickThrough) {
      await attempt(async () => {
        await getCurrentWindow().setIgnoreCursorEvents(false);
        clickThrough = false;
      });
      if (clickThrough) return;
    }
    await resize("dashboard", app.view !== "dashboard" || !compact);
  }

  async function enableClickThrough() {
    wheelOpen = false;
    await attempt(async () => {
      await getCurrentWindow().setIgnoreCursorEvents(true);
      clickThrough = true;
    });
  }

  async function moveTo(target: Placement, animate = true) {
    const window = getCurrentWindow();
    const monitor = (await currentMonitor()) ?? (await primaryMonitor());
    if (!monitor) return;
    const { position, size } = monitor.workArea;
    const [from, frame] = await Promise.all([window.outerPosition(), window.outerSize()]);
    const margin = Math.round((compact && app.view === "dashboard" ? 4 : 14) * monitor.scaleFactor);
    const remainingX = Math.max(0, size.width - frame.width);
    const remainingY = Math.max(0, size.height - frame.height);
    const insetX = Math.min(margin, remainingX / 2);
    const insetY = Math.min(margin, remainingY / 2);
    const endX =
      position.x + (target.endsWith("left") ? insetX : target.endsWith("right") ? remainingX - insetX : remainingX / 2);
    const endY = position.y + (target.startsWith("Top") ? insetY : remainingY - insetY);
    const duration = animate && !matchMedia("(prefers-reduced-motion: reduce)").matches ? 360 : 0;
    const start = performance.now();
    let progress = 0;
    do {
      progress = duration === 0 ? 1 : Math.min((performance.now() - start) / duration, 1);
      const eased = 1 - (1 - progress) ** 4;
      await window.setPosition(
        new PhysicalPosition(
          Math.round(from.x + (endX - from.x) * eased),
          Math.round(from.y + (endY - from.y) * eased),
        ),
      );
      if (progress < 1) await new Promise<number>((resolve) => requestAnimationFrame(resolve));
    } while (progress < 1);
  }

  async function pinTo(target: Placement) {
    wheelOpen = false;
    moving = true;
    await attempt(async () => {
      await getCurrentWindow().setAlwaysOnTop(true);
      pinned = true;
      await moveTo(target);
      placement = target;
      localStorage.setItem(placementKey, target);
    });
    moving = false;
  }

  async function unpin() {
    wheelOpen = false;
    await attempt(async () => {
      await getCurrentWindow().setAlwaysOnTop(false);
      pinned = false;
      placement = null;
      localStorage.removeItem(placementKey);
    });
  }
  $effect(() => {
    if (!session) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });
  async function resize(view: View, mini = false) {
    if (resizing || moving) return;
    resizing = true;
    await attempt(async () => {
      await getCurrentWindow().setSize(
        new LogicalSize(view === "dashboard" ? 390 : 1020, mini ? 190 : view === "dashboard" ? 438 : 700),
      );
      app.view = view;
      compact = mini;
      wheelOpen = false;
      if (pinned && placement) await moveTo(placement, false);
    });
    resizing = false;
  }
  async function toggle() {
    busy = true;
    await attempt(async () => {
      if (session) await api.stopSession();
      else await api.startSession(name.trim(), "", protect);
      app.status = await api.getStatus();
      name = "";
    });
    busy = false;
  }
</script>

<svelte:window
  onkeydown={(event) => {
    if (event.key === "Escape") wheelOpen = false;
  }}
/>

<div class="companion" class:ambient={compact && app.view === "dashboard"} class:passthrough={clickThrough}>
  <header>
    <button
      class="identity"
      aria-label="Drag FolderPal"
      title="Move FolderPal. Ctrl+Alt+Space opens the workspace."
      onpointerdown={() => void attempt(() => getCurrentWindow().startDragging())}
    >
      <span class="petal" aria-hidden="true"><i></i><i></i><i></i></span> FolderPal <span class="grip">⠿</span>
    </button>
    <div class="window-actions">
      <button
        aria-label="Pin placement"
        aria-haspopup="dialog"
        aria-expanded={wheelOpen}
        class:active={pinned}
        disabled={moving}
        onpointerdown={(event) => {
          event.preventDefault();
          (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
          wheelOrigin = { x: event.clientX, y: event.clientY };
          wheelOpen = true;
        }}
      >
        Pin
      </button>
      {#if !compact || app.view !== "dashboard"}<button onclick={() => void resize("dashboard", true)}>
          Mini
        </button>{/if}
      <button aria-label="Hide to system tray" onclick={() => void attempt(() => getCurrentWindow().hide())}>×</button>
    </div>
  </header>
  {#if app.view === "dashboard"}
    {#key compact}
      <main class:mini={compact} class="home">
        <section class="focus-surface" class:running={!!session}>
          <div class="timer-row">
            <div>
              <div class="eyebrow">{session ? session.name : "Focus"}</div>
              <div class="clock">{session ? formatDuration(Math.max(0, now - session.startedAt)) : "00:00"}</div>
            </div>
            <button class="focus-button" disabled={busy} onclick={toggle}>
              {busy ? (session ? "Finishing…" : protect ? "Snapshotting…" : "Starting…") : session ? "Finish" : "Begin"}
            </button>
          </div>
          {#if !session}
            <label class="work-prompt">
              <span>What are you working on?</span>
              <input
                class="focus-input"
                bind:value={name}
                placeholder="Session name (optional)"
                onkeydown={(event) => {
                  if (event.key === "Enter" && !busy) void toggle();
                }}
              />
            </label>
            {#if !compact}
              <label class="work-prompt">
                <span><input type="checkbox" bind:checked={protect} disabled={busy} /> Enable session rollback</span>
                <span class="muted">Snapshot enabled folders, up to 512 MiB and 25,000 entries.</span>
              </label>
            {/if}
          {/if}
        </section>
        {#if !compact}
          <section class="activity" aria-labelledby="session-activity-heading">
            <h2 class="section-label" id="session-activity-heading">
              Session activity {#if session}<span>{session.eventCount}</span>{/if}
            </h2>
            {#each app.live.filter((e) => e.sessionId === session?.id).slice(0, 2) as event (event.id)}
              <button class="file-row" onclick={() => void attempt(() => api.revealPath(event.path))}>
                <span>{event.fileName}</span><small>{event.kind}</small>
              </button>
            {:else}
              <p class="activity-empty">
                {#if folders.length === 0}
                  <button onclick={() => void resize("contracts")}>Add a watched folder</button>
                {:else}
                  {session ? "No file changes yet" : "Start a session to track file changes"}
                {/if}
              </p>
            {/each}
          </section>
          <nav class="companion-shortcuts" aria-label="FolderPal tools">
            {#each nav as item}
              <button onclick={() => void resize(item.id)}>
                {item.label}
                {#if item.id === "violations" && app.status?.activeViolations}
                  <span class="shortcut-count">{app.status.activeViolations}</span>
                {/if}
              </button>
            {/each}
          </nav>
        {/if}
      </main>
    {/key}
  {:else}
    <nav class="workspace-nav">
      <button onclick={() => void resize("dashboard", true)}>← Timer</button>{#each nav as item}<button
          aria-current={app.view === item.id ? "page" : undefined}
          class:chosen={app.view === item.id}
          onclick={() => {
            app.location = "";
            app.createRule = false;
            app.view = item.id;
          }}
        >
          {item.label}
        </button>{/each}
    </nav>
    {#if app.task || app.status?.scanning}
      <div class="flex items-center justify-between bg-indigo-950 px-5 py-1 text-xs" role="status">
        {app.task || "Indexing " + app.scanFolder + "…"}
        <button class="btn btn-sm" onclick={() => attempt(() => invoke("cancel_task"))}>Cancel</button>
      </div>
    {/if}
    {#if app.safetyAlert}
      <div class="flex items-center justify-between gap-3 bg-rose-950 px-4 py-2 text-sm text-rose-100" role="alert">
        <span><strong>{app.safetyAlert.title}</strong> · {app.safetyAlert.body}</span>
        <button class="btn btn-sm" onclick={() => (app.safetyAlert = null)}>Dismiss</button>
      </div>
    {/if}
    {#key app.view}
      <main class="workspace">
        {#if app.view === "sessions"}<Sessions />{:else if app.view === "contracts"}<Contracts
          />{:else if app.view === "violations"}<Violations
          />{:else if app.view === "search" || app.view === "disk"}<Search />{:else if app.view === "backup"}<Backup
          />{:else if app.view === "duplicates"}<Duplicates />{:else}<Settings />{/if}
      </main>
    {/key}
  {/if}
  <PinWheel
    open={wheelOpen}
    origin={wheelOrigin}
    {placement}
    {pinned}
    canClickThrough={compact && app.view === "dashboard"}
    onplace={(target) => void pinTo(target)}
    onclickthrough={() => void enableClickThrough()}
    onunpin={() => void unpin()}
    onclose={() => (wheelOpen = false)}
  />
  <ConfirmDialog />
</div>
<div class="toast-stack" role="status">
  {#each app.toasts as item (item.id)}<div class:error={item.kind === "error"}>{item.text}</div>{/each}
</div>
