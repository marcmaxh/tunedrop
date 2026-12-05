<script lang="ts">
  import type { Summary } from '../api'
  import { t, tm } from '../i18n'

  let { summary, onmore, onopen }: { summary: Summary; onmore: () => void; onopen: () => void } = $props()

  const it = $derived(summary.itunes)

  const headline = $derived.by(() => {
    if (summary.cancelled) return t('ui.result_cancelled', { count: summary.done })
    if (it?.running && it.added > 0) return it.added === 1 ? t('ui.itunes_added_one') : t('ui.itunes_added', { count: it.added })
    return summary.done === 1 ? t('ui.result_done_one') : t('ui.result_done', { count: summary.done })
  })
  const bad = $derived((summary.failed > 0 || (it?.not_added.length ?? 0) > 0) && summary.done === 0)
</script>

<section class="result">
  <div class="check" class:bad aria-hidden="true">{bad ? '!' : '✓'}</div>
  <h1>{headline}</h1>
  {#if it && !it.running}<p class="big">{t('ui.itunes_closed')}</p>{/if}
  {#if it && it.running && it.pending > 0}<p class="big">{t('ui.itunes_pending', { count: it.pending })}</p>{/if}
  {#if summary.skipped}<p class="muted">{t('ui.result_skipped', { count: summary.skipped })}</p>{/if}
  {#if it && it.not_added.length}
    <div class="attention">
      <p>{t('ui.itunes_not_added')}</p>
      <ul>{#each it.not_added as f}<li><b>{f}</b></li>{/each}</ul>
    </div>
  {/if}
  {#if summary.failed}
    <div class="attention">
      <p>{t('ui.result_failed', { count: summary.failed })}</p>
      <ul>{#each summary.failures as f}<li><b>{f.file}</b> — {tm(f.message)}</li>{/each}</ul>
    </div>
  {/if}
  <div class="row center">
    {#if summary.done && !it}<button class="primary" onclick={onopen}>{t('ui.open_folder')}</button>{/if}
    {#if it && it.not_added.length}<button class="secondary" onclick={onopen}>{t('ui.open_itunes_folder')}</button>{/if}
    <button class={summary.done && !it ? 'secondary' : 'primary'} onclick={onmore}>{t('ui.convert_more')}</button>
  </div>
</section>
