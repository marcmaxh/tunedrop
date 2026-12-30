<script lang="ts">
  import { onDestroy, onMount } from 'svelte'
  import { api, type DownloadsFound } from '../api'
  import { t, songs } from '../i18n'

  // Type an artist or album, tick what was found in Downloads, add it.
  let {
    folder,
    query = $bindable(''),
    onadd,
    onerror,
  }: { folder: string; query?: string; onadd: (paths: string[]) => void; onerror: (e: unknown) => void } = $props()

  let found = $state<DownloadsFound | null>(null)
  /** What `found` is the answer to. */
  let answered = $state('')
  let picked = $state<Record<string, boolean>>({})
  let timer: ReturnType<typeof setTimeout> | undefined
  let latest = 0

  const folderName = $derived(folder.split(/[\\/]/).filter(Boolean).pop() ?? folder)
  const chosen = $derived(found ? found.hits.filter((h) => picked[h.path]).map((h) => h.path) : [])

  function typed() {
    clearTimeout(timer)
    const mine = ++latest
    if (!query.trim()) {
      found = null
      return
    }
    // Wait for a short pause in typing.
    timer = setTimeout(() => search(query.trim(), mine), 250)
  }

  async function search(q: string, mine: number) {
    try {
      const f = await api.searchDownloads(q)
      if (!f || mine !== latest) return
      // Keep ticks only for what is still in sight, so nothing unseen is added.
      // A single result can only be the one meant.
      picked = Object.fromEntries(f.hits.map((h) => [h.path, f.hits.length === 1 || !!picked[h.path]]))
      found = f
      answered = q
    } catch (e) {
      if (mine !== latest) return
      clear()
      onerror(e)
    }
  }

  function clear() {
    query = ''
    typed()
  }

  // Back here with words still typed (nothing could be added): search again.
  onMount(typed)
  onDestroy(() => {
    clearTimeout(timer)
    latest++
  })
</script>

<form
  class="search"
  role="search"
  onsubmit={(e) => {
    e.preventDefault()
    if (chosen.length) onadd(chosen)
  }}
>
  <label for="search-input">{t('ui.search.label', { folder: folderName })}</label>
  <div class="row">
    <input
      id="search-input"
      class="val"
      autocomplete="off"
      spellcheck="false"
      bind:value={query}
      oninput={typed}
      onkeydown={(e) => e.key === 'Escape' && clear()}
      placeholder={t('ui.search.placeholder')}
    />
    {#if query}<button class="secondary" type="button" onclick={clear}>{t('ui.search.clear')}</button>{/if}
  </div>

  {#if query.trim()}
    {#if !found}
      <p class="muted" role="status">{t('ui.search.busy')}</p>
    {:else if !found.hits.length}
      <p role="status">{t('ui.search.nothing', { query: answered, folder: folderName })}</p>
    {:else}
      <div class="row small">
        <span class="muted" role="status">{t('ui.search.found', { count: found.hits.length + found.more })}</span>
        <div class="spacer"></div>
        {#if found.hits.length > 1}
          <button class="link" type="button" onclick={() => (picked = Object.fromEntries(found!.hits.map((h) => [h.path, true])))}>{t('ui.yt.all')}</button>
          <button class="link" type="button" onclick={() => (picked = {})}>{t('ui.yt.none')}</button>
        {/if}
      </div>
      <ul class="hits">
        {#each found.hits as h (h.path)}
          <li>
            <label class="check">
              <input type="checkbox" bind:checked={picked[h.path]} />
              <span class="title">
                {h.name}
                {#if h.inside}<span class="muted small sub">{t('ui.search.in', { folder: h.inside })}</span>{/if}
              </span>
              <span class="muted small">{songs(h.songs)}</span>
            </label>
          </li>
        {/each}
        {#if found.more}<li class="muted small">{t('ui.search.more', { count: found.more })}</li>{/if}
      </ul>
      <button class="primary" type="submit" disabled={!chosen.length}>
        {chosen.length === 0 ? t('ui.search.add_none') : chosen.length === 1 ? t('ui.search.add_one') : t('ui.search.add', { count: chosen.length })}
      </button>
    {/if}
  {/if}
</form>
