import type { EventKind, RuleSpec, Severity } from "./api";

export function formatSize(bytes: number | null | undefined): string {
  if (bytes == null) return "";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[unit]}`;
}

const pad = (n: number) => String(n).padStart(2, "0");

export function formatTime(ms: number): string {
  const d = new Date(ms);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function formatDateTime(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  return hours > 0 ? `${hours}h ${pad(minutes)}m` : `${minutes}m ${pad(seconds)}s`;
}

export function parentOf(path: string): string {
  const i = path.lastIndexOf("\\");
  return i > 0 ? path.slice(0, i) : path;
}

export const kindStyle: Record<EventKind, string> = {
  created: "bg-emerald-500/15 text-emerald-300",
  modified: "bg-sky-500/15 text-sky-300",
  renamed: "bg-violet-500/15 text-violet-300",
  moved: "bg-amber-500/15 text-amber-300",
  deleted: "bg-rose-500/15 text-rose-300",
  downloaded: "bg-teal-500/15 text-teal-300",
};

export const severityStyle: Record<Severity, string> = {
  info: "bg-sky-500/15 text-sky-300",
  warning: "bg-amber-500/15 text-amber-300",
  error: "bg-rose-500/15 text-rose-300",
};

export const ruleTypeLabel: Record<RuleSpec["type"], string> = {
  filename_pattern: "Filename pattern",
  allowed_extensions: "Allowed extensions",
  forbidden_extensions: "Forbidden extensions",
  max_size: "Maximum size",
  not_empty: "No empty files",
  max_name_length: "Maximum name length",
  max_depth: "Maximum folder depth",
  required_paths: "Required paths",
  forbidden_paths: "Forbidden paths",
  max_files: "Maximum file count",
  min_files: "Minimum file count",
  max_total_size: "Maximum total size",
  no_empty_folders: "No empty folders",
  lowercase: "Lowercase names",
  uppercase: "Uppercase names",
  path_pattern: "Path pattern",
  max_age: "Maximum age",
  modified_before: "Modified before",
  no_duplicates: "No duplicate content",
};

export function describeSpec(spec: RuleSpec): string {
  switch (spec.type) {
    case "required_paths":
    case "forbidden_paths":
      return ruleTypeLabel[spec.type] + " · " + spec.paths.join(", ");
    case "max_files":
    case "min_files":
      return ruleTypeLabel[spec.type] + " · " + spec.count;
    case "max_total_size":
      return "Total up to " + formatSize(spec.bytes);
    case "path_pattern":
      return "Path matches /" + spec.pattern + "/";
    case "max_age":
      return "Modified within " + spec.days + " days";
    case "modified_before":
      return "Flag changes before " + new Date(spec.timestamp).toLocaleDateString();
    case "no_empty_folders":
    case "lowercase":
    case "uppercase":
      return ruleTypeLabel[spec.type];
    case "filename_pattern":
      return `${spec.mode === "must" ? "Name must match" : "Name must not match"} /${spec.pattern}/`;
    case "allowed_extensions":
      return `Only ${spec.extensions.map((e) => `.${e}`).join(", ")}`;
    case "forbidden_extensions":
      return `No ${spec.extensions.map((e) => `.${e}`).join(", ")}`;
    case "max_size":
      return `At most ${formatSize(spec.bytes)}`;
    case "not_empty":
      return "Files must not be empty";
    case "max_name_length":
      return `Names up to ${spec.length} characters`;
    case "max_depth":
      return spec.depth === 0 ? "No files in sub-folders" : `At most ${spec.depth} sub-folder level(s)`;
    case "no_duplicates":
      return "No two files with identical content (BLAKE3)";
  }
}
