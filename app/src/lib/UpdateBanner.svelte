<script lang="ts">
  import { onMount } from 'svelte'
  import { inTauri } from '../api'
  import { t } from '../i18n'

  // Checks GitHub Releases shortly after start, downloads quietly, and offers
  // a single button. Never interrupts a conversion.
  let { busy }: { busy: boolean } = $props()

  let ready = $state(false)
  let installing = $state(false)
  let update: { install: () => Promise<void> } | null = null

  onMount(() => {
    if (!inTauri || import.meta.env.DEV) return
    const timer = setTimeout(async () => {
      try {
        const { check } = await import('@tauri-apps/plugin-updater')
        const u = await check()
        if (!u) return
        await u.download()
        update = u
        ready = true
      } catch (e) {
        console.warn('update check failed', e)
      }
    }, 3000)
    return () => clearTimeout(timer)
  })

  async function install() {
    if (!update) return
    installing = true
    try {
      await update.install()
      const { relaunch } = await import('@tauri-apps/plugin-process')
      await relaunch()
    } catch (e) {
      console.warn('update failed', e)
      installing = false
    }
  }
</script>

{#if ready && !busy}
  <div class="update" role="status">
    <span>{t('ui.update_ready')}</span>
    <button class="primary" onclick={install} disabled={installing}>{installing ? t('ui.updating') : t('ui.update_now')}</button>
  </div>
{/if}
