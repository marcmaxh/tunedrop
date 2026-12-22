<script lang="ts">
  import type { AppInfo, OnConflict, Preview } from '../api'
  import { t, tm } from '../i18n'

  let {
    info,
    preview,
    selected = $bindable(),
    asking = $bindable(),
    disabled,
    onconvert,
    onadvanced,
    onfolder,
    onitunes,
    onitunesfolder,
  }: {
    info: AppInfo
    preview: Preview | null
    selected: string
    /** Asking what to do with songs that are already there. */
    asking: boolean
    disabled: boolean
    onconvert: (c: OnConflict) => void
    onadvanced: () => void
    onfolder: () => void
    onitunes: (on: boolean) => void
    /** Pick the iTunes folder; resolves true once one is set. */
    onitunesfolder: () => Promise<boolean>
  } = $props()

  const current = $derived(info.profiles.find((p) => p.id === selected))
  const others = $derived(info.profiles.filter((p) => p.id !== selected))
  const total = $derived(preview?.tracks.length ?? 0)
  const nothing = $derived(!!preview && preview.refused === total)
  const refusalReason = $derived(preview?.tracks.find((tr) => tr.refused)?.summary)
  const it = $derived(preview?.itunes_option ?? null)
  const toItunes = $derived(!!it && it.on && it.possible)
  // The folder this choice saves to: its own, or the usual one.
  const savePath = $derived(
    preview?.destination.type === 'folder'
      ? preview.destination.path
      : preview?.destination.type === 'itunes_not_set'
        ? preview.destination.fallback
        : info.save_folder,
  )

  async function go() {
    // The iTunes folder is asked for once, right when it's first needed.
    if (toItunes && !it?.folder && !(await onitunesfolder())) return
    if (preview && preview.conflicts + preview.already_added > 0) asking = true
    else onconvert('skip')
  }
</script>

<section class="convert">
  {#if preview && preview.refused > 0}
    <p class="warn">
      {nothing ? t('ui.refused_all') : t('ui.refused_some', { count: preview.refused })}{refusalReason ? tm(refusalReason) : ''}
    </p>
  {/if}

  {#if asking && preview && preview.already_added > 0}
    {@const count = preview.already_added + preview.conflicts}
    <div class="ask" role="alertdialog" aria-labelledby="already-title">
      <p id="already-title" class="big">{count === 1 ? t('ui.already_title_one') : t('ui.already_title', { count })}</p>
      <div class="row">
        <button class="primary" onclick={() => onconvert('skip')}>{t('ui.already_skip')}</button>
        <button class="secondary" onclick={() => onconvert('keep_both')}>{t('ui.already_again')}</button>
        <div class="spacer"></div>
        <button class="link" onclick={() => (asking = false)}>{t('ui.back')}</button>
      </div>
    </div>
  {:else if asking && preview && preview.conflicts > 0}
    <div class="ask" role="alertdialog" aria-labelledby="conflict-title">
      <p id="conflict-title" class="big">{t('ui.conflict_title', { count: preview.conflicts })}</p>
      <div class="row">
        <button class="primary" onclick={() => onconvert('skip')}>{t('ui.conflict_skip')}</button>
        <button class="secondary" onclick={() => onconvert('keep_both')}>{t('ui.conflict_keep_both')}</button>
        <button class="secondary" onclick={() => onconvert('replace')}>{t('ui.conflict_replace')}</button>
        <div class="spacer"></div>
        <button class="link" onclick={() => (asking = false)}>{t('ui.back')}</button>
      </div>
    </div>
  {:else}
    <button class="primary huge" onclick={go} disabled={disabled || !preview || nothing}>
      <span>{t('ui.convert')}</span>
      <span class="sub">{current?.name}</span>
    </button>

    {#if it}
      <div class="itunes">
        <label class="check big">
          <input type="checkbox" checked={it.on} disabled={!it.possible} onchange={(e) => onitunes(e.currentTarget.checked)} />
          {t('ui.add_to_itunes')}
        </label>
        {#if it.on && !it.possible}
          <span class="muted">{t('ui.itunes_not_possible', { path: savePath })}</span>
        {:else if it.on && !it.folder}
          <button class="secondary" onclick={onitunesfolder}>{t('ui.itunes_choose')}</button>
        {:else if it.on}
          <span class="muted">{t('ui.itunes_on')}</span>
          <button class="link small" onclick={onitunesfolder}>{t('ui.itunes_change')}</button>
        {/if}
      </div>
      {#if it.on && it.possible && !it.folder}<p class="muted center small">{t('ui.itunes_choose_hint')}</p>{/if}
    {/if}

    {#if !toItunes}
      <p class="muted center">
        {t('ui.save_to', { path: savePath })}
        <button class="link" onclick={onfolder}>{t('ui.change')}</button>
      </p>
    {/if}

    <div class="row wrap center">
      <span class="muted">{t('ui.other_choices')}</span>
      {#each others as p (p.id)}
        <button class="chip" onclick={() => (selected = p.id)}>{p.name}</button>
      {/each}
      <button class="link" onclick={onadvanced}>{t('ui.advanced')}</button>
    </div>
  {/if}
</section>
