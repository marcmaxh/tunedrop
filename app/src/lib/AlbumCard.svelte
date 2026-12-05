<script lang="ts">
  import { api, type Album, type Preview } from '../api'
  import { t, tm, songs, duration } from '../i18n'

  let {
    album,
    plan,
    onremove,
    onreview,
  }: { album: Album; plan: Preview | null; onremove: () => void; onreview: () => void } = $props()

  let cover = $state<string | null>(null)
  let open = $state(false)

  $effect(() => {
    void album.lookup.reviewed // reload after a new cover was chosen
    const id = album.tracks[0]?.id
    if (id === undefined) return
    api.albumCover(id).then((c) => (cover = c)).catch(() => (cover = null))
  })

  const planFor = (id: number) => plan?.tracks.find((p) => p.id === id)
  const total = $derived(album.tracks.reduce((s, tr) => s + tr.duration, 0))
  // One line per album when every track gets the same treatment.
  const summaries = $derived([...new Set(album.tracks.map((tr) => planFor(tr.id)?.summary).filter(Boolean).map((m) => tm(m!)))])
  const artist = $derived(album.artist ?? (album.tracks.some((tr) => tr.artist) ? t('ui.various_artists') : t('ui.unknown_artist')))
  const refused = $derived(album.tracks.filter((tr) => planFor(tr.id)?.refused).length)
</script>

<article class="album">
  <div class="cover">
    {#if cover}<img src={cover} alt="" />{:else}<div class="nocover" aria-hidden="true">♪</div>{/if}
  </div>
  <div class="info">
    <h2>{album.title}</h2>
    <p class="artist">{artist}{album.year ? ` · ${album.year}` : ''}</p>
    <p class="muted">
      {songs(album.tracks.length)} · {duration(total)} · {album.quality ? tm(album.quality) : t('ui.mixed_quality')}
    </p>
    {#if summaries.length === 1 && refused === 0}
      <p class="plan">→ {summaries[0]}</p>
    {/if}
    {#if album.lookup.state === 'searching'}
      <p class="muted small">{t('ui.looking_up')}</p>
    {:else if album.lookup.needs_review}
      <p class="found">{t('ui.details_found')} <button class="secondary small" onclick={onreview}>{t('ui.review')}</button></p>
    {:else if album.missing_tags}
      <p class="warn">{t('ui.missing_tags')}</p>
    {/if}
    <div class="row">
      <button class="link" onclick={() => (open = !open)} aria-expanded={open}>{open ? '▾' : '▸'} {songs(album.tracks.length)}</button>
      <div class="spacer"></div>
      <button class="link" onclick={onreview}>{t('ui.edit_details')}</button>
      <button class="link" onclick={onremove}>{t('ui.remove')}</button>
    </div>
  </div>
  {#if open}
    <ol class="tracks">
      {#each album.tracks as tr (tr.id)}
        {@const p = planFor(tr.id)}
        <li class:refused={p?.refused}>
          <span class="num">{tr.number ?? ''}</span>
          <span class="title">{tr.title}</span>
          <span class="muted">{duration(tr.duration)}</span>
          {#if p && (summaries.length > 1 || p.refused)}<span class="plan small">{tm(p.summary)}</span>{/if}
        </li>
      {/each}
    </ol>
  {/if}
</article>
