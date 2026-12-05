<script lang="ts">
  import { api, type Field, type Review, type TagSet } from '../api'
  import { t } from '../i18n'

  // Review screen: current and suggested values side by side. Suggestions
  // for empty fields start ticked; changing a filled field needs a tick.
  let {
    albumKey,
    progress,
    ondone,
    onerror,
  }: {
    albumKey: string
    progress: string | null
    ondone: () => void
    onerror: (e: unknown) => void
  } = $props()

  type Choice = { use: boolean; value: string; suggested: string | null }

  const albumFields: Field[] = ['album', 'album_artist', 'year', 'genre', 'compilation']
  const numeric: Field[] = ['track', 'track_total', 'disc', 'disc_total', 'year']

  let review = $state<Review | null>(null)
  let edition = $state<string | null>(null)
  let album = $state<Record<string, Choice>>({})
  let tracks = $state<Record<number, Record<string, Choice>>>({})
  /** Values typed by hand per song: track number, title, artist. */
  let edited = $state<Record<number, Partial<Record<Field, string>>>>({})
  const songFields: Field[] = ['track', 'title', 'artist']
  let useCover = $state(false)
  let proposedCover = $state<string | null>(null)
  let touched = $state(false)
  let saving = $state(false)

  function str(v: unknown): string {
    return v === null || v === undefined || v === false ? '' : v === true ? '1' : String(v)
  }

  async function load(ed: string | null) {
    try {
      const r = await api.review(albumKey, ed)
      review = r
      edition = r.selected
      const a: Record<string, Choice> = {}
      for (const f of albumFields) {
        const cur = r.album_current.find(([k]) => k === f)?.[1] ?? null
        const row = r.album_rows.find((x) => x.field === f)
        a[f] = { use: !!row?.preselected, value: row?.proposed ?? str(cur), suggested: row?.proposed ?? null }
        if (row && !row.preselected) a[f].value = str(cur)
      }
      album = a
      const tr: Record<number, Record<string, Choice>> = {}
      for (const track of r.tracks) {
        tr[track.id] = {}
        for (const row of track.rows) {
          tr[track.id][row.field] = { use: row.preselected, value: row.proposed ?? '', suggested: row.proposed }
        }
      }
      tracks = tr
      edited = {}
      useCover = r.cover_proposed
      touched = false
      proposedCover = r.selected ? await api.releaseCover(r.selected) : null
      if (!proposedCover) useCover = false
    } catch (e) {
      onerror(e)
    }
  }

  $effect(() => {
    load(null)
  })

  function setField(tags: TagSet, f: Field, value: string) {
    const v = value.trim()
    if (f === 'compilation') tags.compilation = v === '1'
    else if (numeric.includes(f)) (tags as any)[f] = v ? Number.parseInt(v, 10) || null : null
    else (tags as any)[f] = v || null
  }

  /**
   * The tags to save for each song. `onlyMissing` = "Accept all missing":
   * exactly the pre-selected suggestions, nothing else.
   */
  function result(onlyMissing: boolean) {
    if (!review) return []
    const r = review
    return r.tracks.map((track) => {
      const tags: TagSet = { ...track.current }
      for (const row of r.album_rows) {
        const c = album[row.field]
        const take = onlyMissing || !c ? row.preselected : c.use
        if (take) setField(tags, row.field, onlyMissing || !c ? row.proposed ?? '' : c.value)
      }
      if (!onlyMissing) {
        // Values typed by hand for album fields without a suggestion.
        for (const f of albumFields) {
          const c = album[f]
          if (c?.use && !r.album_rows.some((row) => row.field === f)) setField(tags, f, c.value)
        }
      }
      for (const row of track.rows) {
        const c = tracks[track.id]?.[row.field]
        const take = onlyMissing || !c ? row.preselected : c.use
        if (take) setField(tags, row.field, onlyMissing || !c ? row.proposed ?? '' : c.value)
      }
      if (!onlyMissing) for (const [f, v] of Object.entries(edited[track.id] ?? {})) setField(tags, f as Field, v ?? '')
      return { id: track.id, tags }
    })
  }

  async function save(onlyMissing: boolean) {
    if (!review) return
    saving = true
    try {
      const coverFrom = (onlyMissing ? review.cover_proposed && !!proposedCover : useCover) ? edition : null
      await api.applyReview(review.key, result(onlyMissing), coverFrom)
      ondone()
    } catch (e) {
      onerror(e)
    } finally {
      saving = false
    }
  }

  async function keep() {
    if (!review) return
    await api.skipReview(review.key)
    ondone()
  }

  function varies(f: Field): boolean {
    if (!review) return false
    const vals = new Set(review.tracks.map((tr) => str((tr.current as any)[f])))
    return vals.size > 1
  }
  const currentOf = (f: Field) => review?.album_current.find(([k]) => k === f)?.[1] ?? null
  const editionInfo = $derived(review?.editions.find((e) => e.id === edition))
</script>

<div class="overlay">
  <div class="dialog review" role="dialog" aria-modal="true" aria-labelledby="rv-title">
    {#if !review}
      <div class="spinner" aria-hidden="true"></div>
    {:else}
      <header class="row">
        <div>
          <h1 id="rv-title">{t('ui.review_title')}</h1>
          <p class="muted">{review.title}{progress ? ` · ${progress}` : ''}</p>
        </div>
      </header>

      {#if review.lookup === 'no_match' || review.lookup === 'none'}
        <p class="attention">{t('ui.review_no_match')}</p>
      {:else if review.lookup === 'failed'}
        <p class="attention">{t('ui.review_failed')}</p>
      {:else}
        <p class="muted">{t('ui.review_intro')}</p>
      {/if}

      {#if review.editions.length > 1}
        <h2>{t('ui.edition')}</h2>
        <select
          value={edition}
          onchange={(e) => {
            touched = true
            load(e.currentTarget.value)
          }}
        >
          {#each review.editions as ed}
            <option value={ed.id}>
              {ed.title}{ed.artist ? ` — ${ed.artist}` : ''} · {t('ui.edition_line', {
                date: ed.date ?? '?',
                country: ed.country ?? '?',
                format: ed.format || '?',
                tracks: ed.tracks,
              })}{ed.label ? ` · ${ed.label}` : ''}
            </option>
          {/each}
        </select>
      {:else if editionInfo}
        <p class="muted small">
          {editionInfo.title} · {t('ui.edition_line', {
            date: editionInfo.date ?? '?',
            country: editionInfo.country ?? '?',
            format: editionInfo.format || '?',
            tracks: editionInfo.tracks,
          })}
        </p>
      {/if}

      <h2>{t('ui.album_section')}</h2>
      <div class="covers row">
        <figure>
          {#if review.cover_current}<img src={review.cover_current} alt="" />{:else}<div class="nocover">♪</div>{/if}
          <figcaption class="small muted">{t('ui.you_have')}</figcaption>
        </figure>
        {#if proposedCover}
          <span class="arrow" aria-hidden="true">→</span>
          <figure>
            <img src={proposedCover} alt="" />
            <figcaption>
              <label class="check small"><input type="checkbox" bind:checked={useCover} onchange={() => (touched = true)} /> {t('ui.use_this_cover')}</label>
            </figcaption>
          </figure>
        {:else if review.selected}
          <span class="muted small">{t('ui.no_cover_online')}</span>
        {/if}
      </div>

      <table class="fields">
        <thead><tr><th></th><th>{t('ui.you_have')}</th><th>{t('ui.suggested')}</th></tr></thead>
        <tbody>
          {#each albumFields as f}
            {@const c = album[f]}
            {#if c}
              <tr>
                <th scope="row">{t(`field.${f}`)}</th>
                <td class="cur">{varies(f) ? t('ui.varies') : (f === 'compilation' ? (currentOf(f) ? '✓' : '—') : currentOf(f) ?? t('ui.empty'))}</td>
                <td>
                  {#if f === 'compilation'}
                    <label class="check">
                      <input
                        type="checkbox"
                        checked={c.use ? c.value === '1' : currentOf(f) === '1'}
                        onchange={(e) => {
                          c.use = true
                          c.value = e.currentTarget.checked ? '1' : ''
                          touched = true
                        }}
                      />
                    </label>
                  {:else}
                    <div class="row">
                      {#if c.suggested !== null}
                        <input type="checkbox" bind:checked={c.use} onchange={() => (touched = true)} aria-label={t(`field.${f}`)} />
                      {/if}
                      <input
                        class="val"
                        class:on={c.use}
                        value={c.use ? c.value : c.suggested ?? c.value}
                        placeholder={currentOf(f) ?? ''}
                        oninput={(e) => {
                          c.value = e.currentTarget.value
                          c.use = true
                          touched = true
                        }}
                      />
                    </div>
                  {/if}
                </td>
              </tr>
            {/if}
          {/each}
        </tbody>
      </table>

      <h2>{t('ui.songs_section')}</h2>
      <ol class="songs">
        {#each review.tracks as track (track.id)}
          {@const ch = tracks[track.id] ?? {}}
          <li>
            <div class="row song">
              {#each songFields as f}
                <input
                  class="val {f}"
                  value={edited[track.id]?.[f] ?? (ch[f]?.use ? ch[f].value : str((track.current as any)[f]))}
                  placeholder={f === 'title' ? track.file : t(`field.${f}`)}
                  inputmode={f === 'track' ? 'numeric' : undefined}
                  oninput={(e) => {
                    edited[track.id] = { ...(edited[track.id] ?? {}), [f]: e.currentTarget.value }
                    touched = true
                  }}
                  aria-label={t(`field.${f}`)}
                />
              {/each}
            </div>
            {#each Object.entries(ch) as [f, c]}
              {#if edited[track.id]?.[f as Field] === undefined}
                <label class="check small sugg">
                  <input type="checkbox" bind:checked={c.use} onchange={() => (touched = true)} />
                  {t(`field.${f}`)}: <span class="muted">{str((track.current as any)[f]) || t('ui.empty')}</span> → <b>{c.suggested}</b>
                </label>
              {/if}
            {/each}
          </li>
        {/each}
      </ol>

      <div class="row actions">
        {#if review.album_rows.some((r) => r.preselected) || review.tracks.some((tr) => tr.rows.some((r) => r.preselected))}
          <button class="primary" onclick={() => save(true)} disabled={saving}>{t('ui.accept_missing')}</button>
        {/if}
        {#if touched}
          <button class="secondary" onclick={() => save(false)} disabled={saving}>{t('ui.save_choices')}</button>
        {/if}
        <div class="spacer"></div>
        <button class="link" onclick={keep} disabled={saving}>{t('ui.keep_mine')}</button>
      </div>
    {/if}
  </div>
</div>
