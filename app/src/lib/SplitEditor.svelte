<script lang="ts">
  import { api, type Music, type SplitEditor } from '../api'
  import { t, duration as fmt } from '../i18n'

  // Split points are never used without being shown here first (unless they
  // come from a cue sheet or chapters, which are shown on the album card).
  let {
    trackId,
    ondone,
    oncancel,
    onerror,
  }: { trackId: number; ondone: (m: Music) => void; oncancel: () => void; onerror: (e: unknown) => void } = $props()

  type Row = { time: string; title: string; start: number }

  let editor = $state<SplitEditor | null>(null)
  let rows = $state<Row[]>([])
  let invalid = $state(false)
  let audio: HTMLAudioElement | null = null
  let playing = $state<number | null>(null)

  /** 245.5 → "4:05.50" */
  function show(secs: number): string {
    const m = Math.floor(secs / 60)
    const s = secs - m * 60
    return `${m}:${s.toFixed(2).padStart(5, '0')}`
  }

  /** "4:05.5" / "1:02:03" / "245" → seconds, or NaN. */
  function parse(text: string): number {
    const parts = text.trim().split(':').map(Number)
    if (!parts.length || parts.some((p) => Number.isNaN(p) || p < 0)) return Number.NaN
    return parts.reduce((acc, p) => acc * 60 + p, 0)
  }

  $effect(() => {
    api
      .splitSuggest(trackId)
      .then((e) => {
        editor = e
        rows = e.songs.map((s) => ({ time: show(s.start), title: s.title ?? '', start: s.start }))
      })
      .catch((e) => onerror(e))
  })

  function starts(): number[] {
    return rows.map((r, i) => (i === 0 ? 0 : parse(r.time)))
  }

  function valid(): boolean {
    const st = starts()
    const total = editor?.duration ?? 0
    return st.length >= 2 && st.every((s, i) => !Number.isNaN(s) && (i === 0 || s >= st[i - 1] + 1) && s <= total - 1)
  }

  async function listen(i: number) {
    const at = i === 0 ? 0 : parse(rows[i].time)
    if (Number.isNaN(at)) return
    try {
      audio?.pause()
      playing = i
      const url = await api.splitPreview(trackId, at)
      audio = new Audio(url)
      audio.onended = () => (playing = null)
      await audio.play()
    } catch (e) {
      playing = null
      onerror(e)
    }
  }

  function addRow() {
    const last = rows[rows.length - 1]
    const total = editor?.duration ?? 0
    const lastStart = last ? parse(last.time) || 0 : 0
    const at = Math.min(total - 1, lastStart + (total - lastStart) / 2)
    rows = [...rows, { time: show(at), title: '', start: at }]
  }

  async function use() {
    if (!valid()) {
      invalid = true
      return
    }
    audio?.pause()
    try {
      const st = starts()
      ondone(await api.splitApply(trackId, rows.map((r, i) => ({ start: st[i], title: r.title || null, duration: 0 }))))
    } catch (e) {
      onerror(e)
    }
  }

  function cancel() {
    audio?.pause()
    oncancel()
  }
</script>

<div class="overlay">
  <div class="dialog review" role="dialog" aria-modal="true" aria-labelledby="split-title">
    <h1 id="split-title">{t('ui.split_title')}</h1>
    {#if !editor}
      <div class="row"><div class="spinner" aria-hidden="true"></div><p class="big">{t('ui.split_working')}</p></div>
    {:else}
      {#if editor.source === 'silence'}
        <p class="attention">{t('ui.split_intro_silence')}</p>
      {:else if editor.source === 'music_brainz'}
        <p class="muted">{t('ui.split_intro_mb')}</p>
      {:else}
        <p class="muted">{t('ui.split_intro_reliable')}</p>
      {/if}

      <table class="fields">
        <thead><tr><th>#</th><th>{t('ui.start')}</th><th>{t('field.title')}</th><th></th></tr></thead>
        <tbody>
          {#each rows as row, i}
            <tr>
              <td class="cur">{i + 1}</td>
              <td>
                {#if i === 0}
                  <span class="muted">0:00.00</span>
                {:else}
                  <input class="val time" bind:value={row.time} title={t('ui.time_hint')} oninput={() => (invalid = false)} />
                {/if}
              </td>
              <td><input class="val" bind:value={row.title} placeholder={`Track ${i + 1}`} /></td>
              <td>
                <div class="row">
                  <button class="secondary small" onclick={() => listen(i)} disabled={playing === i}>▶ {t('ui.listen')}</button>
                  {#if i > 0}
                    <button class="link small danger" onclick={() => (rows = rows.filter((_, j) => j !== i))}>{t('ui.remove_song')}</button>
                  {/if}
                </div>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="muted small">{t('ui.time_hint')} · {fmt(editor.duration)}</p>
      {#if invalid}<p class="warn">{t('ui.split_invalid')}</p>{/if}

      <div class="row actions">
        <button class="primary" onclick={use}>{t('ui.use_songs', { count: rows.length })}</button>
        <button class="secondary" onclick={addRow}>{t('ui.add_split')}</button>
        <div class="spacer"></div>
        <button class="link" onclick={cancel}>{t('ui.cancel_edit')}</button>
      </div>
    {/if}
  </div>
</div>
