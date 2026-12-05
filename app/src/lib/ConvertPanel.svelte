<script lang="ts">
  import type { AppInfo, OnConflict, Preview } from '../api'
  import { t, tm } from '../i18n'

  let {
    info,
    preview,
    selected = $bindable(),
    disabled,
    onconvert,
    onadvanced,
    onfolder,
  }: {
    info: AppInfo
    preview: Preview | null
    selected: string
    disabled: boolean
    onconvert: (c: OnConflict) => void
    onadvanced: () => void
    onfolder: () => void
  } = $props()

  let asking = $state(false)

  const current = $derived(info.profiles.find((p) => p.id === selected))
  const others = $derived(info.profiles.filter((p) => p.id !== selected))
  const total = $derived(preview?.tracks.length ?? 0)
  const nothing = $derived(!!preview && preview.refused === total)
  const refusalReason = $derived(preview?.tracks.find((tr) => tr.refused)?.summary)

  function destinationText(): string {
    const d = preview?.destination
    if (!d) return ''
    if (d.type === 'itunes') return t('ui.save_to', { path: d.path })
    if (d.type === 'itunes_not_set') return t('ui.itunes_later', { path: d.fallback })
    return t('ui.save_to', { path: d.path })
  }

  function go() {
    if (preview && preview.conflicts > 0) asking = true
    else onconvert('skip')
  }
</script>

<section class="convert">
  {#if preview && preview.refused > 0}
    <p class="warn">
      {nothing ? t('ui.refused_all') : t('ui.refused_some', { count: preview.refused })}{refusalReason ? tm(refusalReason) : ''}
    </p>
  {/if}

  {#if asking && preview}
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
    <p class="muted center">
      {destinationText()}
      {#if preview?.destination.type !== 'itunes'}<button class="link" onclick={onfolder}>{t('ui.change')}</button>{/if}
    </p>
    <div class="row wrap center">
      <span class="muted">{t('ui.other_choices')}</span>
      {#each others as p (p.id)}
        <button class="chip" onclick={() => (selected = p.id)}>{p.name}</button>
      {/each}
      <button class="link" onclick={onadvanced}>{t('ui.advanced')}</button>
    </div>
  {/if}
</section>
