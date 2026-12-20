import { listen } from "@tauri-apps/api/event";
import { api, type FileEvent, type Status } from "./api";

export type View =
  "dashboard" | "sessions" | "contracts" | "violations" | "search" | "settings" | "disk" | "duplicates" | "backup";

interface Toast {
  id: number;
  text: string;
  kind: "error" | "ok";
}

export const app = $state({
  folder: null as number | null,
  location: "",
  createRule: false,
  revision: 0,
  task: "",
  scanFolder: "",
  view: "dashboard" as View,
  status: null as Status | null,
  /** Newest first; events recorded since the window opened. */
  live: [] as FileEvent[],
  /** Bumped whenever violations / sessions change so views know to reload. */
  violationsVersion: 0,
  sessionsVersion: 0,
  selectedSessionId: null as number | null,
  safetyAlert: null as { title: string; body: string } | null,
  pro: null as Awaited<ReturnType<typeof api.proStatus>> | null,
  toasts: [] as Toast[],
});

let toastId = 0;

export function toast(text: string, kind: Toast["kind"] = "ok") {
  const id = ++toastId;
  app.toasts.push({ id, text, kind });
  setTimeout(
    () => {
      app.toasts = app.toasts.filter((t) => t.id !== id);
    },
    kind === "error" ? 6000 : 3000,
  );
}

/** Runs a backend call, surfacing any failure as a toast instead of an unhandled rejection. */
export async function attempt<T>(action: () => Promise<T>): Promise<T | undefined> {
  try {
    return await action();
  } catch (error) {
    toast(String(error), "error");
    return undefined;
  }
}

export async function refreshStatus() {
  const status = await attempt(api.getStatus);
  if (status) app.status = status;
}

export function openSession(id: number) {
  app.selectedSessionId = id;
  app.view = "sessions";
}

export async function init() {
  await listen<string>("scan-folder", ({ payload }) => (app.scanFolder = payload));
  await listen<string>("scan-error", ({ payload }) => toast(payload, "error"));
  await listen<string>("task-progress", ({ payload }) => (app.task = payload));
  await listen("catalog-changed", () => app.revision++);
  await listen<FileEvent>("file-event", ({ payload }) => {
    app.live.unshift(payload);
    if (app.live.length > 300) app.live.length = 300;
    const session = app.status?.activeSession;
    if (session?.id === payload.sessionId) session.eventCount++;
  });
  await listen("violations-changed", () => {
    app.violationsVersion++;
    void refreshStatus();
  });
  await listen<{ title: string; body: string }>("violation-alert", ({ payload }) => {
    toast(`${payload.title}: ${payload.body.replace(/\n/g, " · ")}`);
  });
  await listen<[string, string]>("safety-alert", ({ payload: [title, body] }) => {
    app.safetyAlert = { title, body };
    toast(title, "error");
  });
  await listen("session-changed", () => {
    app.sessionsVersion++;
    void refreshStatus();
  });
  await listen<boolean>("scan-state", ({ payload }) => {
    if (app.status) app.status.scanning = payload;
    if (!payload) void refreshStatus();
  });
  void refreshPro();
  await refreshStatus();
}

export async function refreshPro() {
  const status = await attempt(api.proStatus);
  app.pro = status ?? { active: false, configured: true };
}
