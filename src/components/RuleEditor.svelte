<script lang="ts">
  import { untrack } from "svelte";
  import {
    api,
    type FolderInfo,
    type PatternCheck,
    type Rule,
    type RuleInput,
    type RuleSpec,
    type Severity,
  } from "../lib/api";
  import { ruleTypeLabel } from "../lib/format";
  import { app, attempt } from "../lib/store.svelte";

  interface Props {
    rule: Rule | null;
    folders: FolderInfo[];
    onclose: (saved: boolean) => void;
  }

  let { rule, folders, onclose }: Props = $props();

  type RuleType = RuleSpec["type"];

  interface Template {
    label: string;
    name: string;
    type: RuleType;
    pattern?: string;
    mode?: "must" | "must_not";
    extensions?: string;
    sizeMb?: number;
  }

  const templates: Template[] = [
    { label: "No empty folders", name: "No empty folders", type: "no_empty_folders" },
    { label: "Recent files", name: "Updated in 30 days", type: "max_age" },
    { label: "Lowercase", name: "Lowercase names", type: "lowercase" },
    { label: "No spaces", name: "No spaces in file names", type: "filename_pattern", pattern: "\\s", mode: "must_not" },
    {
      label: "Date prefix",
      name: "Names start with YYYY-MM-DD",
      type: "filename_pattern",
      pattern: "^\\d{4}-\\d{2}-\\d{2}[_ -]",
      mode: "must",
    },
    {
      label: "lower_snake_case",
      name: "lower_snake_case names",
      type: "filename_pattern",
      pattern: "^[a-z0-9]+(_[a-z0-9]+)*(\\.[a-z0-9]+)*$",
      mode: "must",
    },
    {
      label: "No executables",
      name: "No executables or scripts",
      type: "forbidden_extensions",
      extensions: "exe, msi, bat, cmd, ps1, vbs, scr",
    },
    {
      label: "Documents only",
      name: "Documents only",
      type: "allowed_extensions",
      extensions: "pdf, docx, xlsx, pptx, txt, md",
    },
    { label: "Max 100 MB", name: "Files up to 100 MB", type: "max_size", sizeMb: 100 },
    { label: "No duplicates", name: "No duplicate files", type: "no_duplicates" },
  ];

  // The form is seeded once from the rule being edited; the editor is recreated for each rule.
  const initial = untrack(() => $state.snapshot(rule));
  const spec = initial?.spec;

  let name = $state(initial?.name ?? "");
  let folderId = $state<number | null>(
    initial ? initial.folderId : untrack(() => (app.createRule ? app.folder : null)),
  );
  let scope = $state(initial?.scope ?? "");
  let severity = $state<Severity>(initial?.severity ?? "warning");
  let enabled = $state(initial?.enabled ?? true);
  let type = $state<RuleType>(spec?.type ?? "filename_pattern");

  let target = $state<"folder" | "file">(initial?.target ?? "file");
  const flexible = $derived(["filename_pattern", "path_pattern", "lowercase", "uppercase"].includes(type));
  const effective = $derived(
    flexible
      ? target
      : ["required_paths", "forbidden_paths", "min_files", "max_files", "max_total_size", "no_empty_folders"].includes(
            type,
          )
        ? "folder"
        : "file",
  );
  let paths = $state(spec && "paths" in spec ? spec.paths.join("\n") : "");
  let amount = $state(spec && "count" in spec ? spec.count : spec?.type === "max_age" ? spec.days : 30);
  let date = $state(
    new Date(spec?.type === "modified_before" ? spec.timestamp : Date.now()).toISOString().slice(0, 10),
  );
  let pattern = $state(spec?.type === "filename_pattern" || spec?.type === "path_pattern" ? spec.pattern : "");
  let mode = $state<"must" | "must_not">(spec?.type === "filename_pattern" ? spec.mode : "must");
  let extensions = $state(
    spec?.type === "allowed_extensions" || spec?.type === "forbidden_extensions" ? spec.extensions.join(", ") : "",
  );
  let sizeMb = $state(spec?.type === "max_size" || spec?.type === "max_total_size" ? spec.bytes / (1024 * 1024) : 100);
  let length = $state(spec?.type === "max_name_length" ? spec.length : 80);
  let depth = $state(spec?.type === "max_depth" ? spec.depth : 2);

  let sample = $state("");
  let check = $state<PatternCheck | null>(null);
  let saving = $state(false);

  function applyTemplate(template: Template) {
    name = template.name;
    type = template.type;
    if (template.pattern !== undefined) pattern = template.pattern;
    if (template.mode) mode = template.mode;
    if (template.extensions !== undefined) extensions = template.extensions;
    if (template.sizeMb !== undefined) sizeMb = template.sizeMb;
  }

  // Patterns are validated by the Rust regex engine, the one that will enforce them.
  $effect(() => {
    const [currentPattern, currentSample] = [pattern, sample];
    if (type !== "filename_pattern" || !currentPattern) {
      check = null;
      return;
    }
    const timer = setTimeout(async () => {
      check = (await attempt(() => api.checkPattern(currentPattern, currentSample))) ?? null;
    }, 200);
    return () => clearTimeout(timer);
  });

  const sampleVerdict = $derived.by(() => {
    if (!check?.valid || !sample) return null;
    const passes = mode === "must" ? check.matches : !check.matches;
    return passes ? "Sample passes this rule" : "Sample would be flagged";
  });

  function buildSpec(): RuleSpec {
    const list = extensions
      .split(/[,;\s]+/)
      .map((e) => e.trim())
      .filter(Boolean);
    switch (type) {
      case "required_paths":
      case "forbidden_paths":
        return {
          type,
          paths: paths
            .split("\n")
            .map((p) => p.trim())
            .filter(Boolean),
        };
      case "max_files":
      case "min_files":
        return { type, count: amount };
      case "max_total_size":
        return { type, bytes: Math.round(sizeMb * 1048576) };
      case "max_age":
        return { type, days: amount };
      case "modified_before":
        return { type, timestamp: +new Date(date) };
      case "path_pattern":
        return { type, pattern };
      case "filename_pattern":
        return { type, pattern, mode };
      case "allowed_extensions":
      case "forbidden_extensions":
        return { type, extensions: list };
      case "max_size":
        return { type, bytes: Math.max(0, Math.round(sizeMb * 1024 * 1024)) };
      case "max_name_length":
        return { type, length: Math.max(1, Math.round(length)) };
      case "max_depth":
        return { type, depth: Math.max(0, Math.round(depth)) };
      default:
        return { type };
    }
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    saving = true;
    const input: RuleInput = {
      target: effective,
      id: initial?.id ?? null,
      folderId,
      name,
      scope: scope.trim() || null,
      severity,
      enabled,
      spec: buildSpec(),
    };
    const id = await attempt(() => api.saveRule(input));
    saving = false;
    if (id !== undefined) onclose(true);
  }
</script>

<div class="fixed inset-0 z-40 flex items-center justify-center bg-black/60 p-6">
  <form class="card flex max-h-full w-full max-w-2xl flex-col bg-slate-900" onsubmit={save}>
    <header class="flex items-center justify-between border-b border-slate-800 px-5 py-3">
      <h2 class="text-base font-semibold text-white">{initial ? "Edit rule" : "New rule"}</h2>
      <button type="button" class="btn btn-ghost btn-sm" onclick={() => onclose(false)}>Close</button>
    </header>

    <div class="space-y-4 overflow-y-auto px-5 py-4">
      {#if !initial}
        <div>
          <span class="label">Start from a template</span>
          <div class="flex flex-wrap gap-1.5">
            {#each templates as template}
              <button type="button" class="btn btn-sm" onclick={() => applyTemplate(template)}>{template.label}</button>
            {/each}
          </div>
        </div>
      {/if}

      <div class="grid grid-cols-2 gap-4">
        <label class="col-span-2">
          <span class="label">Rule name</span>
          <input class="input" bind:value={name} placeholder="e.g. Invoices are named INV-0000" required />
        </label>
        <label>
          <span class="label">Check</span>
          <select class="input" bind:value={type}>
            {#each Object.entries(ruleTypeLabel) as [value, label]}
              <option {value}>{label}</option>
            {/each}
          </select>
        </label>
        <label>
          <span class="label">Applies to folder</span>
          <select class="input" bind:value={folderId}>
            <option value={null}>All watched folders</option>
            {#each folders as folder}
              <option value={folder.id}>{folder.path}</option>
            {/each}
          </select>
        </label>
      </div>

      <div class="rounded-lg border border-slate-800 bg-slate-950/60 p-4">
        {#if flexible}
          <label class="label">
            Target<select class="input mb-3" bind:value={target}>
              <option value="file">File</option><option value="folder">Folder</option>
            </select>
          </label>
        {:else}<p class="helper-text mb-2">Target · {effective}</p>{/if}
        {#if type === "required_paths" || type === "forbidden_paths"}
          <label>
            Relative paths, one per line<textarea class="input" rows="3" required bind:value={paths}></textarea>
          </label>
        {:else if type === "min_files" || type === "max_files" || type === "max_age"}
          <label>
            {type === "max_age" ? "Days since modification" : "Files in watched tree"}<input
              class="input"
              type="number"
              min="0"
              required
              bind:value={amount}
            />
          </label>
        {:else if type === "modified_before"}
          <label>Flag files older than (UTC)<input class="input" type="date" required bind:value={date} /></label>
        {:else if type === "path_pattern"}
          <label>Full path regular expression<input class="input" required bind:value={pattern} /></label>
        {:else if type === "lowercase" || type === "uppercase" || type === "no_empty_folders"}
          <p>{ruleTypeLabel[type]}</p>
        {:else if type === "filename_pattern"}
          <div class="grid grid-cols-3 gap-3">
            <label>
              <span class="label">File name</span>
              <select class="input" bind:value={mode}>
                <option value="must">must match</option>
                <option value="must_not">must not match</option>
              </select>
            </label>
            <label class="col-span-2">
              <span class="label">Regular expression</span>
              <input
                class="input font-mono"
                bind:value={pattern}
                placeholder="^INV-\d{'{'}4{'}'}\.pdf$"
                spellcheck="false"
                required
              />
            </label>
            <label class="col-span-3">
              <span class="label">Try a file name</span>
              <input class="input font-mono" bind:value={sample} placeholder="INV-0042.pdf" spellcheck="false" />
            </label>
          </div>
          {#if check && !check.valid}
            <p class="selectable mt-2 font-mono text-xs whitespace-pre-wrap text-rose-300">{check.error}</p>
          {:else if sampleVerdict}
            <p class="mt-2 text-xs {sampleVerdict.includes('passes') ? 'text-emerald-300' : 'text-amber-300'}">
              {sampleVerdict}
            </p>
          {/if}
          <p class="helper-text mt-2">
            The pattern checks the file name and extension. Use ^ and $ to match the whole name.
          </p>
        {:else if type === "allowed_extensions" || type === "forbidden_extensions"}
          <label>
            <span class="label">
              {type === "allowed_extensions" ? "Only these extensions" : "Never these extensions"}
            </span>
            <input
              class="input font-mono"
              bind:value={extensions}
              placeholder="pdf, docx, xlsx"
              spellcheck="false"
              required
            />
          </label>
        {:else if type === "max_size" || type === "max_total_size"}
          <label>
            <span class="label">Limit (MiB)</span>
            <input class="input w-40" type="number" min="0" step="any" bind:value={sizeMb} required />
          </label>
        {:else if type === "max_name_length"}
          <label>
            <span class="label">Longest allowed name (characters)</span>
            <input class="input w-40" type="number" min="1" step="1" bind:value={length} required />
          </label>
        {:else if type === "max_depth"}
          <label>
            <span class="label">Deepest allowed sub-folder level (0 = root only)</span>
            <input class="input w-40" type="number" min="0" step="1" bind:value={depth} required />
          </label>
        {:else if type === "no_duplicates"}
          <p class="muted">When files in a folder have identical contents, FolderPal flags the newer copies.</p>
        {:else}
          <p class="helper-text">FolderPal flags empty files.</p>
        {/if}
      </div>

      <div class="grid grid-cols-2 gap-4">
        <label>
          <span class="label">Only check names matching (optional)</span>
          <input class="input font-mono" bind:value={scope} placeholder="*.pdf; report_*" spellcheck="false" />
        </label>
        <label>
          <span class="label">Severity</span>
          <select class="input" bind:value={severity}>
            <option value="info">Info</option>
            <option value="warning">Warning</option>
            <option value="error">Error</option>
          </select>
        </label>
      </div>
      <label class="flex items-center gap-2">
        <input type="checkbox" class="size-4 accent-indigo-500" bind:checked={enabled} />
        <span>Rule is enabled</span>
      </label>
    </div>

    <footer class="flex justify-end gap-2 border-t border-slate-800 px-5 py-3">
      <button type="button" class="btn" onclick={() => onclose(false)}>Cancel</button>
      <button type="submit" class="btn btn-primary" disabled={saving || (check !== null && !check.valid)}>
        {initial ? "Save rule" : "Create rule"}
      </button>
    </footer>
  </form>
</div>
