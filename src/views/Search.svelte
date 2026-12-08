<script lang="ts">
  import { api, type SearchHit } from "../lib/api";
  import EventList from "../components/EventList.svelte";
  import { attempt } from "../lib/store.svelte";

  let query = $state("");
  let hits = $state<SearchHit[]>([]);
  let searched = $state(false);

  $effect(() => {
    const text = query.trim();
    if (!text) {
      hits = [];
      searched = false;
      return;
    }
    const timer = setTimeout(async () => {
      const found = await attempt(() => api.searchEvents(text));
      if (found && query.trim() === text) {
        hits = found;
        searched = true;
      }
    }, 200);
    return () => clearTimeout(timer);
  });
</script>

<div class="flex h-full flex-col">
  <header class="border-b border-slate-800 px-6 py-4">
    <h2 class="text-base font-semibold text-white">Search all sessions</h2>
    <!-- svelte-ignore a11y_autofocus -->
    <input
      class="input mt-3"
      bind:value={query}
      type="search"
      aria-label="Search file history"
      placeholder="Search by file name, folder, or extension"
      spellcheck="false"
      autofocus
    />
    <p class="helper-text mt-2">
      Search includes previous names and locations. Partial words match from the start of a name.
    </p>
  </header>
  <div class="min-h-0 flex-1 overflow-y-auto">
    <EventList
      events={hits}
      dated
      empty={searched ? "No files match your search." : "Enter a search term to get started."}
    />
  </div>
</div>
