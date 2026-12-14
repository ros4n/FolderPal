import { invoke } from "@tauri-apps/api/core";

export type EventKind = "created" | "modified" | "renamed" | "moved" | "deleted" | "downloaded";
export const EVENT_KINDS: EventKind[] = ["created", "modified", "renamed", "moved", "deleted", "downloaded"];

export type Severity = "info" | "warning" | "error";

export interface Folder {
  id: number;
  path: string;
  recursive: boolean;
  enabled: boolean;
  createdAt: number;
}

export interface FolderInfo extends Folder {
  exists: boolean;
  source: "usn" | "notify" | "off";
  activeViolations: number;
  fileCount: number;
}

export interface Session {
  id: number;
  name: string;
  note: string;
  startedAt: number;
  endedAt: number | null;
  eventCount: number;
}

export interface SessionStats {
  byKind: Partial<Record<EventKind, number>>;
  distinctFiles: number;
  totalBytes: number;
}

export interface FileEvent {
  id: number;
  sessionId: number;
  folderId: number | null;
  kind: EventKind;
  path: string;
  oldPath: string | null;
  fileName: string;
  extension: string | null;
  size: number | null;
  hash: string | null;
  isDir: boolean;
  source: "usn" | "notify";
  occurredAt: number;
}

export interface SearchHit extends FileEvent {
  sessionName: string;
}

export type RuleSpec =
  | { type: "required_paths" | "forbidden_paths"; paths: string[] }
  | { type: "max_files" | "min_files"; count: number }
  | { type: "max_total_size"; bytes: number }
  | { type: "path_pattern"; pattern: string }
  | { type: "max_age"; days: number }
  | { type: "modified_before"; timestamp: number }
  | { type: "lowercase" | "uppercase" | "no_empty_folders" }
  | { type: "filename_pattern"; pattern: string; mode: "must" | "must_not" }
  | { type: "allowed_extensions"; extensions: string[] }
  | { type: "forbidden_extensions"; extensions: string[] }
  | { type: "max_size"; bytes: number }
  | { type: "not_empty" }
  | { type: "max_name_length"; length: number }
  | { type: "max_depth"; depth: number }
  | { type: "no_duplicates" };

export interface RuleInput {
  target: "file" | "folder";
  id: number | null;
  folderId: number | null;
  name: string;
  scope: string | null;
  severity: Severity;
  enabled: boolean;
  spec: RuleSpec;
}

export interface Rule extends RuleInput {
  id: number;
  createdAt: number;
}

export interface Violation {
  id: number;
  folderId: number;
  ruleId: number;
  ruleName: string;
  path: string;
  fileName: string;
  message: string;
  severity: Severity;
  detectedAt: number;
  resolvedAt: number | null;
  dismissed: boolean;
}

export type ViolationStatus = "active" | "dismissed" | "resolved";

export interface Settings {
  notifications: boolean;
  useUsn: boolean;
  closeToTray: boolean;
  ignorePatterns: string[];
  maxHashMb: number;
}

export interface Status {
  folders: FolderInfo[];
  activeSession: Session | null;
  activeViolations: number;
  scanning: boolean;
  monitorNotes: string[];
}

export interface PatternCheck {
  valid: boolean;
  error: string | null;
  matches: boolean;
}

export interface RollbackPreview {
  token: string;
  restore: string[];
  remove: string[];
}

export interface DeliveryPlan {
  violations: Violation[];
  fixes: { source: string; destination: string | null; hash: string }[];
  token: string;
  undoAvailable: boolean;
  unverifiedDuplicates: number;
}

export const api = {
  proStatus: () => invoke<{ active: boolean; configured: boolean }>("pro_status"),
  activatePro: (license: string) => invoke<{ active: boolean; configured: boolean }>("activate_pro", { license }),
  replayEvents: (sessionId: number, offset: number) => invoke<FileEvent[]>("replay_events", { sessionId, offset }),
  rollbackPreview: (id: number, undo: boolean) => invoke<RollbackPreview | null>("rollback_preview", { id, undo }),
  rollbackApply: (id: number, undo: boolean, token: string) => invoke<void>("rollback_apply", { id, undo, token }),
  plantCanary: (folderId: number) => invoke<string>("plant_canary", { folderId }),
  deliveryPlan: (folderId: number) => invoke<DeliveryPlan>("delivery_plan", { folderId }),
  deliveryApply: (folderId: number, token: string) => invoke<void>("delivery_apply", { folderId, token }),
  deliveryUndo: (folderId: number) => invoke<void>("delivery_undo", { folderId }),
  exportDeliveryReport: (
    id: number,
    path: string,
    files: string[],
    brand: string,
    template: "midnight" | "forest" | "graphite",
  ) => invoke<string>("export_delivery_report", { id, path, files, brand, template }),
  verifyDeliveryReport: (manifestPath: string, pdfPath: string) =>
    invoke<string>("verify_delivery_report", { manifestPath, pdfPath }),
  getStatus: () => invoke<Status>("get_status"),

  addFolder: (path: string, recursive: boolean) => invoke<Folder>("add_folder", { path, recursive }),
  updateFolder: (id: number, recursive: boolean, enabled: boolean) =>
    invoke<void>("update_folder", { id, recursive, enabled }),
  removeFolder: (id: number) => invoke<void>("remove_folder", { id }),
  scanFolders: (folderId: number | null = null) => invoke<void>("scan_folders", { folderId }),

  listRules: () => invoke<Rule[]>("list_rules"),
  saveRule: (rule: RuleInput) => invoke<number>("save_rule", { rule }),
  deleteRule: (id: number) => invoke<void>("delete_rule", { id }),
  checkPattern: (pattern: string, sample: string) => invoke<PatternCheck>("check_pattern", { pattern, sample }),

  listViolations: (status: ViolationStatus, folderId: number | null, limit = 500) =>
    invoke<Violation[]>("list_violations", { status, folderId, limit }),
  dismissViolation: (id: number, dismissed: boolean) => invoke<void>("dismiss_violation", { id, dismissed }),
  clearResolvedViolations: () => invoke<void>("clear_resolved_violations"),

  listSessions: () => invoke<Session[]>("list_sessions"),
  startSession: (name: string, note: string, protect = false) =>
    invoke<Session>("start_session", { name, note, protect }),
  stopSession: () => invoke<void>("stop_session"),
  deleteSession: (id: number) => invoke<void>("delete_session", { id }),
  sessionStats: (id: number) => invoke<SessionStats>("session_stats", { id }),
  sessionEvents: (sessionId: number, kinds: EventKind[], query: string | null, limit = 500, offset = 0) =>
    invoke<FileEvent[]>("session_events", { sessionId, kinds, query, limit, offset }),
  searchEvents: (query: string, limit = 300) => invoke<SearchHit[]>("search_events", { query, limit }),
  exportSession: (id: number, path: string, format: "json" | "csv") =>
    invoke<number>("export_session", { id, path, format }),

  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),

  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
};
