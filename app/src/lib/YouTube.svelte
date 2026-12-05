<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { api, onYoutube, type Music, type YtChoice, type YtFound } from '../api'
  import { t, tm, duration, type Message } from '../i18n'

  // Paste a link or search, pick songs and a quality, download. The songs
  // then show up on the Check screen like any other music.
  let {
    initial = '',
    ondone,
    onclose,
    onerror,
  }: { initial?: string; ondone: (m: Music) => void; onclose: () => void; onerror: (e: unknown) => void } = $props()

  type Stage = 'input' | 'busy' | 'results' | 'downloading' | 'finished'

  let input = $state(untrack(() => initial))
  let stage = $state<Stage>('input')
  let busyText = $state('')
  let found = $state<YtFound | null>(null)
  let picked = $state<Record<string, boolean>>({})
  let choice = $state<YtChoice>('aac')
  let progress = $state<Record<string, number>>({})
  let failed = $state<Record<string, Message>>({})
  let doneCount = $state(0)
  let summary = $state('')

  const SHOW = 300
  const chosen = $derived(found ? found.entries.filter((e) => picked[e.id]) : [])

  onMount(() => {
    let off: (() => void) | undefined
    onYoutube(
      (e) => {
        if (e.type === 'progress') progress[e.id] = e.fraction
        else if (e.type === 'done') {
          progress[e.id] = 1
          doneCount += 1
        } else failed[e.id] = e.message
      },
      (step) => (busyText = t(`ui.yt.setup.${step}`)),
    ).then((u) => (off = u))
    if (untrack(() => initial).trim()) find()
    return () => off?.()
  })

  async function find() {
    if (!input.trim()) return
    stage = 'busy'
    busyText = t('ui.yt.searching')
    try {
      const f = await api.youtubeInspect(input)
      found = f
      picked = Object.fromEntries(f.entries.map((e) => [e.id, f.select_all]))
      choice = f.offers.some((o) => o.choice === 'aac') ? 'aac' : 'best'
      stage = 'results'
    } catch (e) {
      stage = 'input'
      onerror(e)
    }
  }

  async function download() {
    if (!chosen.length) return
    stage = 'downloading'
    progress = {}
    failed = {}
    doneCount = 0
    try {
      const r = await api.youtubeDownload(
        chosen.map((e) => e.id),
        choice,
      )
      summary = t('ui.yt.done', { count: r.done })
      ondone(r.music)
      stage = 'finished'
    } catch (e) {
      stage = 'results'
      onerror(e)
    }
  }

  function offerText(c: YtChoice, kbps: number | null): string {
    const k = kbps ? String(Math.round(kbps)) : t(c === 'aac' ? 'ui.yt.about_aac' : 'ui.yt.about_best')
    return t(`ui.yt.offer.${c}`, { kbps: k })
  }

  const titleOf = (id: string) => found?.entries.find((e) => e.id === id)?.title ?? id
</script>

<div class="overlay">
  <div class="dialog review yt" role="dialog" aria-modal="true" aria-labelledby="yt-title">
    <header class="row">
      <h1 id="yt-title">{t('ui.yt.title')}</h1>
      <div class="spacer"></div>
      {#if stage !== 'downloading'}<button class="link" onclick={onclose} aria-label={t('ui.back')}>✕</button>{/if}
    </header>

    {#if stage === 'input' || stage === 'results' || stage === 'finished'}
      <form
        class="row"
        onsubmit={(e) => {
          e.preventDefault()
          find()
        }}
      >
        <input class="val" bind:value={input} placeholder={t('ui.yt.placeholder')} aria-label={t('ui.yt.prompt')} />
        <button class="primary" type="submit" disabled={!input.trim()}>{t('ui.yt.find')}</button>
      </form>
    {/if}

    {#if stage === 'busy'}
      <div class="row center"><div class="spinner" aria-hidden="true"></div><p class="big">{busyText}</p></div>
    {:else if stage === 'results' && found}
      <div class="found">
        <p class="kind">{t(`ui.yt.kind.${found.kind}`)}</p>
        {#if found.title}<h2>{found.title}</h2>{/if}
        {#if found.channel}<p class="muted">{found.channel}</p>{/if}
      </div>

      {#if found.entries.length === 0}
        <p class="warn">{t('ui.yt.nothing')}</p>
      {:else if found.kind !== 'video'}
        <div class="row small">
          <button class="link" onclick={() => (picked = Object.fromEntries(found!.entries.map((e) => [e.id, true])))}>{t('ui.yt.all')}</button>
          <button class="link" onclick={() => (picked = {})}>{t('ui.yt.none')}</button>
        </div>
        <ul class="yt-list">
          {#each found.entries.slice(0, SHOW) as e (e.id)}
            <li>
              <label class="check">
                <input type="checkbox" bind:checked={picked[e.id]} />
                <span class="title">{e.title}</span>
                {#if e.channel && found.kind !== 'album'}<span class="muted small">{e.channel}</span>{/if}
                <span class="muted small">{e.duration ? duration(e.duration) : ''}</span>
              </label>
            </li>
          {/each}
        </ul>
        {#if found.entries.length > SHOW}<p class="muted small">{t('ui.yt.more', { count: found.entries.length - SHOW })}</p>{/if}
      {/if}

      {#if found.entries.length}
        <h2>{t('ui.yt.quality')}</h2>
        <div class="offers">
          {#each found.offers as o}
            <label class="check"><input type="radio" bind:group={choice} value={o.choice} /> {offerText(o.choice, o.kbps)}</label>
          {/each}
        </div>
        <p class="muted small">{t('ui.yt.lossy_note')}</p>
        <p class="muted small">{t('ui.yt.rights')}</p>
        <div class="row actions">
          <button class="primary" onclick={download} disabled={!chosen.length}>
            {chosen.length === 1 ? t('ui.yt.download_one') : t('ui.yt.download', { count: chosen.length })}
          </button>
        </div>
      {/if}
    {:else if stage === 'downloading'}
      <p class="big">{t('ui.yt.downloading', { done: doneCount, total: chosen.length })}</p>
      <ul class="yt-list">
        {#each chosen as e (e.id)}
          <li>
            <span class="title">{e.title}</span>
            {#if failed[e.id]}
              <span class="warn small">✗</span>
            {:else}
              <div class="bar mini"><div style:width="{Math.round((progress[e.id] ?? 0) * 100)}%"></div></div>
            {/if}
          </li>
        {/each}
      </ul>
      <button class="secondary" onclick={() => api.youtubeCancel()}>{t('ui.cancel')}</button>
    {:else if stage === 'finished'}
      <p class="big">{summary}</p>
      {#if Object.keys(failed).length}
        <div class="attention">
          <p>{t('ui.yt.failed')}</p>
          <ul>{#each Object.entries(failed) as [id, m]}<li><b>{titleOf(id)}</b> — {tm(m)}</li>{/each}</ul>
        </div>
      {/if}
      <div class="row actions">
        <button class="primary" onclick={onclose}>{t('ui.yt.show_music')}</button>
      </div>
    {/if}
  </div>
</div>
