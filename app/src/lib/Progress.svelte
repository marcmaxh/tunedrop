<script lang="ts">
  import { t } from '../i18n'

  let {
    total,
    finished,
    fractions,
    analysing,
    cancelling,
    oncancel,
  }: {
    total: number
    finished: number
    fractions: Record<number, number>
    analysing: boolean
    cancelling: boolean
    oncancel: () => void
  } = $props()

  const overall = $derived(total ? Object.values(fractions).reduce((a, b) => a + b, 0) / total : 0)
</script>

<section class="progress">
  <h1>{t('ui.converting', { done: finished, total })}</h1>
  <div class="bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(overall * 100)}>
    <div style:width="{Math.round(overall * 100)}%"></div>
  </div>
  {#if analysing}<p class="muted">{t('ui.analysing')}</p>{/if}
  <button class="secondary" onclick={oncancel} disabled={cancelling}>{cancelling ? t('ui.cancelling') : t('ui.cancel')}</button>
</section>
