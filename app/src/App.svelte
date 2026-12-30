<script lang="ts">
  import { onMount } from 'svelte'
  import { api, confirmDialog, onConvertEvent, onDrop, onItunesWait, onMetadata, pickFiles, pickFolder, pickReportPath, type AppInfo, type Music, type Preview, type Summary, type OnConflict, type ConvertEvent } from './api'
  import { t, tm, type Message } from './i18n'
  import DropZone from './lib/DropZone.svelte'
  import AlbumCard from './lib/AlbumCard.svelte'
  import ConvertPanel from './lib/ConvertPanel.svelte'
  import Progress from './lib/Progress.svelte'
  import Result from './lib/Result.svelte'
  import Advanced from './lib/Advanced.svelte'
  import UpdateBanner from './lib/UpdateBanner.svelte'
  import Review from './lib/Review.svelte'
  import SplitEditor from './lib/SplitEditor.svelte'
  import YouTube from './lib/YouTube.svelte'

  type Stage = 'music' | 'waiting' | 'converting' | 'done'

  let info = $state<AppInfo | null>(null)
  let music = $state<Music>({ albums: [], problems: [], track_count: 0 })
  let stage = $state<Stage>('music')
  let reading = $state(false)
  let hover = $state(false)
  let selected = $state('')
  let preview = $state<Preview | null>(null)
  let error = $state<Message | null>(null)
  let notice = $state<string | null>(null)
  let showAdvanced = $state(false)
  // Review screen: one album at a time; `queue` holds the rest before converting.
  let reviewing = $state<string | null>(null)
  let reviewQueue = $state<string[]>([])
  let reviewTotal = $state(0)
  let pendingConvert = $state<OnConflict | null>(null)
  let asking = $state(false)
  let splitting = $state<number | null>(null)
  let youtube = $state<string | null>(null)

  // Conversion progress
  let fractions = $state<Record<number, number>>({})
  let finished = $state(0)
  let analysing = $state(false)
  let cancelling = $state(false)
  let waitingItunes = $state(false)
  let summary = $state<Summary | null>(null)

  const hasMusic = $derived(music.track_count > 0)
  const defaultProfile = $derived(info?.profiles.find((p) => p.is_default) ?? info?.profiles[0])

  function fail(e: unknown) {
    error = typeof e === 'object' && e && 'key' in e ? (e as Message) : { key: 'error.convert_failed' }
    console.error(e)
  }

  async function add(paths: string[]) {
    if (!paths.length || stage === 'converting') return
    if (stage === 'done') await startOver()
    asking = false
    reading = true
    error = null
    try {
      music = await api.addPaths(paths)
    } catch (e) {
      fail(e)
    } finally {
      reading = false
    }
  }

  async function startOver() {
    music = await api.clear()
    asking = false
    stage = 'music'
    summary = null
    preview = null
    selected = defaultProfile?.id ?? ''
  }

  async function removeAlbum(ids: number[]) {
    music = await api.removeAlbum(ids)
  }

  async function refreshPreview() {
    if (!hasMusic || !selected) {
      preview = null
      return
    }
    try {
      preview = await api.preview(selected)
    } catch (e) {
      fail(e)
    }
  }

  $effect(() => {
    // Re-plan whenever the music, the chosen profile or the profiles change.
    void music
    void selected
    void info
    refreshPreview()
  })

  function onEvent(e: ConvertEvent) {
    if (e.type === 'analysing') analysing = true
    else if (e.type === 'started') analysing = false
    else if (e.type === 'progress') fractions[e.id] = e.fraction
    else if (e.type === 'finished') {
      fractions[e.id] = 1
      finished += 1
    }
  }

  async function refreshMusic() {
    const i = await api.appInfo()
    music = i.music
    // Waiting for lookups before converting: continue once none is running.
    if (stage === 'waiting' && pendingConvert && !music.albums.some((a) => a.lookup.state === 'searching')) {
      const c = pendingConvert
      stage = 'music'
      convert(c)
    }
  }

  /** Albums with suggestions to confirm get the review screen before converting. */
  async function convert(onConflict: OnConflict) {
    if (!selected) return
    if (music.albums.some((a) => a.lookup.state === 'searching')) {
      pendingConvert = onConflict
      stage = 'waiting'
      return
    }
    const toReview = music.albums.filter((a) => a.lookup.needs_review).map((a) => a.key)
    if (toReview.length) {
      pendingConvert = onConflict
      reviewTotal = toReview.length
      reviewQueue = toReview.slice(1)
      reviewing = toReview[0]
      return
    }
    pendingConvert = null
    await runConvert(onConflict)
  }

  async function reviewDone() {
    await refreshMusic()
    if (reviewQueue.length) {
      reviewing = reviewQueue[0]
      reviewQueue = reviewQueue.slice(1)
      return
    }
    reviewing = null
    if (pendingConvert) {
      const c = pendingConvert
      pendingConvert = null
      await runConvert(c)
    }
  }

  function skipWaiting() {
    // Convert without waiting: open lookups are simply not used.
    const c = pendingConvert
    stage = 'music'
    pendingConvert = null
    if (c) runConvert(c)
  }

  async function runConvert(onConflict: OnConflict) {
    if (!selected) return
    if (!asking) {
      // Details filled in on the review screen can show that iTunes has these songs.
      await refreshPreview()
      if (preview && preview.already_added > 0) {
        asking = true
        return
      }
    }
    asking = false
    stage = 'converting'
    fractions = {}
    finished = 0
    analysing = false
    cancelling = false
    waitingItunes = false
    error = null
    try {
      summary = await api.convert(selected, onConflict)
      stage = 'done'
    } catch (e) {
      fail(e)
      stage = 'music'
    }
  }

  async function cancel() {
    cancelling = true
    await api.cancel()
  }

  async function saveReport() {
    const path = await pickReportPath(t('ui.report_file'))
    if (!path) return
    try {
      await api.saveReport(path)
      notice = t('ui.report_saved')
    } catch (e) {
      fail(e)
    }
  }

  async function setAddToItunes(on: boolean) {
    try {
      setInfo(await api.setAddToItunes(selected, on))
    } catch (e) {
      fail(e)
    }
  }

  /** Asks for iTunes's watched folder; true once one is stored. */
  async function chooseItunesFolder(): Promise<boolean> {
    if (!info) return false
    const f = await pickFolder(info.itunes_folder ?? info.itunes_picker_start)
    if (!f) return false
    try {
      setInfo(await api.chooseItunesFolder(f, false))
      return true
    } catch (e) {
      if ((e as Message)?.key === 'ui.itunes_folder_wrong' && (await confirmDialog(t('ui.itunes_folder_wrong')))) {
        setInfo(await api.chooseItunesFolder(f, true))
        return true
      }
      if ((e as Message)?.key !== 'ui.itunes_folder_wrong') fail(e)
      return false
    }
  }

  /** "Change…" under the Convert button: the folder for the selected choice. */
  async function changeFolder() {
    const f = await pickFolder()
    if (!f) return
    try {
      setInfo(await api.setProfileFolder(selected, f))
    } catch (e) {
      fail(e)
    }
  }

  function setInfo(i: AppInfo) {
    info = i
    if (!i.profiles.some((p) => p.id === selected)) selected = i.profiles.find((p) => p.is_default)?.id ?? i.profiles[0].id
  }

  onMount(() => {
    let unlisten: (() => void)[] = []
    ;(async () => {
      const i = await api.appInfo()
      setInfo(i)
      selected = i.profiles.find((p) => p.is_default)?.id ?? i.profiles[0].id
      music = i.music
      if (!i.ffmpeg_ok) error = { key: 'error.ffmpeg_missing' }
      unlisten.push(await onConvertEvent(onEvent))
      unlisten.push(await onItunesWait(() => (waitingItunes = true)))
      unlisten.push(await onMetadata(refreshMusic))
      unlisten.push(await onDrop({ hover: (on) => (hover = on), drop: add }))
    })()
    return () => unlisten.forEach((u) => u())
  })
</script>

<main class:hover>
  <UpdateBanner busy={stage === 'converting'} />

  {#if error}
    <div class="error" role="alert">
      <span>{tm(error)}</span>
      <button class="link" onclick={() => (error = null)}>✕</button>
    </div>
  {/if}
  {#if notice}
    <div class="notice" role="status">
      <span>{notice}</span>
      <button class="link" onclick={() => (notice = null)}>✕</button>
    </div>
  {/if}

  {#if stage === 'waiting'}
    <section class="progress">
      <div class="spinner" aria-hidden="true"></div>
      <h1>{t('ui.waiting_lookup')}</h1>
      <button class="secondary" onclick={skipWaiting}>{t('ui.skip')}</button>
    </section>
  {:else if stage === 'converting'}
    <Progress total={preview?.tracks.length ?? music.track_count} {finished} {fractions} {analysing} {cancelling} waiting={waitingItunes} oncancel={cancel} />
  {:else if stage === 'done' && summary}
    <Result {summary} onmore={startOver} onopen={() => api.openFolder(summary!.folder).catch(fail)} />
  {:else if !hasMusic}
    <DropZone {reading} {hover} searchFolder={info?.pick_start ?? ''} onadd={add} onerror={fail} onpick={async (folder) => add(await pickFiles(folder, info?.pick_start))} onyoutube={(text) => (youtube = text)} />
  {:else}
    <section class="music">
      <header class="row">
        <h1>{music.albums.length === 1 ? music.albums[0].title : t('ui.songs', { count: music.track_count })}</h1>
        <div class="spacer"></div>
        <button class="secondary" onclick={async () => add(await pickFiles(false, info?.pick_start))} disabled={reading}>{t('ui.add_more')}</button>
        <button class="secondary" onclick={() => (youtube = '')} disabled={reading}>{t('ui.yt.button')}</button>
        <button class="secondary" onclick={startOver} disabled={reading}>{t('ui.start_over')}</button>
      </header>

      {#if reading}<p class="muted">{t('ui.reading')}</p>{/if}

      <div class="scroll">
        {#each music.albums as album (album.id)}
          <AlbumCard
            {album}
            plan={preview}
            onremove={() => removeAlbum(album.tracks.map((tr) => tr.id))}
            onsplit={(id) => (splitting = id)}
            onnosplit={async (id) => {
              try {
                music = await api.splitDisable(id)
              } catch (e) {
                fail(e)
              }
            }}
            onreview={() => {
              reviewQueue = []
              reviewTotal = 1
              pendingConvert = null
              reviewing = album.key
            }}
          />
        {/each}

        {#if preview && preview.notes.length}
          <div class="attention">
            <p><b>{t('ui.attention')}</b></p>
            <ul>{#each preview.notes as n}<li>{tm(n)}</li>{/each}</ul>
          </div>
        {/if}

        {#if music.problems.length}
          <div class="attention">
            <p>{t('ui.unreadable')}</p>
            <ul>{#each music.problems as p}<li><b>{p.file}</b> — {tm(p.message)}</li>{/each}</ul>
          </div>
        {/if}
      </div>
    </section>

    {#if info}
      <ConvertPanel
        {info}
        {preview}
        bind:selected
        bind:asking
        disabled={reading}
        onconvert={convert}
        onadvanced={() => (showAdvanced = true)}
        onfolder={changeFolder}
        onitunes={setAddToItunes}
        onitunesfolder={chooseItunesFolder}
      />
    {/if}
  {/if}

  <footer class="row">
    <button class="link" onclick={saveReport}>{t('ui.save_report')}</button>
    <div class="spacer"></div>
    {#if stage === 'music' && !hasMusic}
      <button class="link" onclick={() => (showAdvanced = true)}>{t('ui.advanced')}</button>
    {/if}
    {#if info}<span class="muted small">{t('ui.version', { version: info.version })}</span>{/if}
  </footer>

  {#if youtube !== null}
    <YouTube
      initial={youtube}
      ondone={(m) => (music = m)}
      onclose={() => (youtube = null)}
      onerror={fail}
    />
  {/if}

  {#if splitting !== null}
    <SplitEditor
      trackId={splitting}
      ondone={(m) => {
        music = m
        splitting = null
      }}
      oncancel={() => (splitting = null)}
      onerror={(e) => {
        fail(e)
        splitting = null
      }}
    />
  {/if}

  {#if reviewing}
    {#key reviewing}
      <Review
        albumKey={reviewing}
        progress={reviewTotal > 1 ? t('ui.review_progress', { n: reviewTotal - reviewQueue.length, total: reviewTotal }) : null}
        ondone={reviewDone}
        onerror={(e) => {
          fail(e)
          reviewing = null
          pendingConvert = null
        }}
      />
    {/key}
  {/if}

  {#if showAdvanced && info}
    <Advanced {info} onclose={() => (showAdvanced = false)} onchange={setInfo} onerror={fail} />
  {/if}
</main>
