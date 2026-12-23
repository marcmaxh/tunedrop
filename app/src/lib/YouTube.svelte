<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte'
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
  /** Songs in the running (or last) download; "Try again" makes it just the failed ones. */
  let queue = $state<string[]>([])
  let clip = $state<{ id: string; state: 'loading' | 'playing' } | null>(null)
  let clipError = $state<string | null>(null)
  let audio: HTMLAudioElement | null = null
  const clips = new Map<string, string>()

  const SHOW = 300
  const have = $derived(new Set(found?.downloaded ?? []))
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

  onDestroy(stopClip)

  function stopClip() {
    audio?.pause()
    audio = null
    if (clip?.state === 'loading') api.youtubeListen(null).catch(() => {})
    clip = null
  }

  async function listen(id: string) {
    const same = clip?.id === id
    stopClip()
    if (same) return
    clipError = null
    clip = { id, state: 'loading' }
    try {
      const url = clips.get(id) ?? (await api.youtubeListen(id))
      if (url) clips.set(id, url)
      // Something else was started, or this was stopped, while it loaded.
      if (clip?.id !== id || clip.state !== 'loading') return
      if (!url) {
        clip = null
        return
      }
      const player = new Audio(url)
      audio = player
      player.onended = () => {
        if (audio === player) clip = null
      }
      clip = { id, state: 'playing' }
      await player.play()
    } catch (e) {
      if (clip?.id !== id) return
      console.error(e)
      clip = null
      clipError = id
    }
  }

  async function find() {
    if (!input.trim()) return
    stopClip()
    clipError = null
    stage = 'busy'
    busyText = t('ui.yt.searching')
    try {
      const f = await api.youtubeInspect(input)
      found = f
      picked = Object.fromEntries(f.entries.map((e) => [e.id, f.kind === 'video' || (f.select_all && !f.downloaded.includes(e.id))]))
      choice = f.offers.some((o) => o.choice === 'aac') ? 'aac' : 'best'
      stage = 'results'
    } catch (e) {
      stage = 'input'
      onerror(e)
    }
  }

  async function download(ids: string[]) {
    if (!ids.length) return
    stopClip()
    queue = ids
    stage = 'downloading'
    progress = {}
    failed = {}
    doneCount = 0
    try {
      const r = await api.youtubeDownload(ids, choice)
      failed = Object.fromEntries(r.failed)
      summary = r.done === 0 ? t('ui.yt.done_none') : r.done === 1 ? t('ui.yt.done_one') : t('ui.yt.done', { count: r.done })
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

{#snippet picture(id: string)}
  <img
    class="thumb"
    src={`https://i.ytimg.com/vi/${encodeURIComponent(id)}/mqdefault.jpg`}
    alt=""
    loading="lazy"
    onerror={(e) => ((e.currentTarget as HTMLElement).style.visibility = 'hidden')}
  />
{/snippet}

{#snippet listenButton(id: string)}
  <button class="secondary small listen" onclick={() => listen(id)}>
    {#if clip?.id === id && clip.state === 'loading'}{t('ui.yt.listen_loading')}
    {:else if clip?.id === id}■ {t('ui.yt.listen_stop')}
    {:else}▶ {t('ui.yt.listen')}{/if}
  </button>
  {#if clipError === id}<span class="warn small">{t('error.youtube_listen')}</span>{/if}
{/snippet}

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
      <div class="found" class:with-picture={found.kind === 'video'}>
        {#if found.kind === 'video' && found.entries[0]}{@render picture(found.entries[0].id)}{/if}
        <div>
        <p class="kind">{t(`ui.yt.kind.${found.songs > 1 ? 'album' : found.kind}`)}</p>
        {#if found.title}<h2>{found.title}</h2>{/if}
        {#if found.channel}<p class="muted">{found.channel}</p>{/if}
        {#if found.kind === 'video' && found.entries[0]}{@render listenButton(found.entries[0].id)}{/if}
        </div>
      </div>
      {#if found.songs > 1}<p class="notice">{t('ui.yt.album_video', { count: found.songs })}</p>{/if}
      {#if found.kind === 'video' && have.size}
        <p class="warn">{t('ui.yt.have_video')}</p>
      {:else if have.size && found.select_all}
        <p class="warn">{have.size === 1 ? t('ui.yt.have_one') : t('ui.yt.have_some', { count: have.size })}</p>
      {/if}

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
                {@render picture(e.id)}
                <span class="title">
                  {e.title}
                  {#if e.channel && found.kind !== 'album'}<span class="muted small sub">{e.channel}</span>{/if}
                  {#if have.has(e.id)}<span class="badge">{t('ui.yt.have')}</span>{/if}
                </span>
                <span class="muted small">{e.duration ? duration(e.duration) : ''}</span>
              </label>
              {@render listenButton(e.id)}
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
          <button class="primary" onclick={() => download(chosen.map((e) => e.id))} disabled={!chosen.length}>
            {found.kind === 'video' && have.size ? t('ui.yt.download_again') : chosen.length === 1 ? t('ui.yt.download_one') : t('ui.yt.download', { count: chosen.length })}
          </button>
        </div>
      {/if}
    {:else if stage === 'downloading'}
      <p class="big">{t('ui.yt.downloading', { done: doneCount, total: queue.length })}</p>
      <ul class="yt-list">
        {#each queue as id (id)}
          <li>
            <span class="title">{titleOf(id)}</span>
            {#if failed[id]}
              <span class="warn small">✗</span>
            {:else}
              <div class="bar mini"><div style:width="{Math.round((progress[id] ?? 0) * 100)}%"></div></div>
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
        {#if Object.keys(failed).length}
          <button class="primary" onclick={() => download(Object.keys(failed))}>{t('ui.yt.try_again')}</button>
        {/if}
        <button class={Object.keys(failed).length ? 'secondary' : 'primary'} onclick={onclose}>{t('ui.yt.show_music')}</button>
      </div>
    {/if}
  </div>
</div>
