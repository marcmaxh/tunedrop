<script lang="ts">
  import type { Summary } from '../api'
  import { t, tm } from '../i18n'

  let { summary, onmore, onopen }: { summary: Summary; onmore: () => void; onopen: () => void } = $props()

  const headline = $derived(
    summary.cancelled
      ? t('ui.result_cancelled', { count: summary.done })
      : summary.done === 1
        ? t('ui.result_done_one')
        : t('ui.result_done', { count: summary.done }),
  )
</script>

<section class="result">
  <div class="check" aria-hidden="true">{summary.failed && !summary.done ? '!' : '✓'}</div>
  <h1>{headline}</h1>
  {#if summary.skipped}<p class="muted">{t('ui.result_skipped', { count: summary.skipped })}</p>{/if}
  {#if summary.failed}
    <div class="attention">
      <p>{t('ui.result_failed', { count: summary.failed })}</p>
      <ul>{#each summary.failures as f}<li><b>{f.file}</b> — {tm(f.message)}</li>{/each}</ul>
    </div>
  {/if}
  <div class="row center">
    {#if summary.done}<button class="primary" onclick={onopen}>{t('ui.open_folder')}</button>{/if}
    <button class="secondary" onclick={onmore}>{t('ui.convert_more')}</button>
  </div>
</section>
