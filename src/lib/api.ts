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
  | { type: "filename_pattern"; pattern: string; mode: "must" | "must_not" }
  | { type: "allowed_extensions"; extensions: string[] }
  | { type: "forbidden_extensions"; extensions: string[] }
  | { type: "max_size"; bytes: number }
  | { type: "not_empty" }
  | { type: "max_name_length"; length: number }
  | { type: "max_depth"; depth: number }
  | { type: "no_duplicates" };

export interface RuleInput {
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

export const api = {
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
  startSession: (name: string, note: string) => invoke<Session>("start_session", { name, note }),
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
