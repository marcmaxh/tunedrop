<script lang="ts">
  import { t } from '../i18n'
  import DownloadSearch from './DownloadSearch.svelte'

  let {
    reading,
    hover,
    searchFolder,
    onadd,
    onpick,
    onyoutube,
    onerror,
  }: {
    reading: boolean
    hover: boolean
    /** The folder the search looks through (normally Downloads). */
    searchFolder: string
    onadd: (paths: string[]) => void
    onpick: (folder: boolean) => void
    onyoutube: (text: string) => void
    onerror: (e: unknown) => void
  } = $props()

  let yt = $state('')
  let query = $state('')
</script>

<section class="drop" class:hover aria-busy={reading}>
  {#if reading}
    <div class="spinner" aria-hidden="true"></div>
    <p class="big">{t('ui.reading')}</p>
  {:else}
    <DownloadSearch folder={searchFolder} bind:query {onadd} {onerror} />
    <!-- Results take the place of the rest, so the search bar never moves. -->
    {#if !query.trim()}
      <div class="ways">
        <svg class="note" viewBox="0 0 64 64" aria-hidden="true">
          <path d="M24 46V14l28-6v32" fill="none" stroke="currentColor" stroke-width="4" stroke-linejoin="round" />
          <circle cx="17" cy="46" r="8" fill="currentColor" />
          <circle cx="45" cy="40" r="8" fill="currentColor" />
        </svg>
        <h1>{t('ui.drop_title')}</h1>
        <p class="muted">{t('ui.drop_hint')}</p>
        <div class="row center">
          <button class="secondary" onclick={() => onpick(false)}>{t('ui.choose_files')}</button>
          <button class="secondary" onclick={() => onpick(true)}>{t('ui.choose_folder')}</button>
        </div>
        <form
          class="yt-box"
          onsubmit={(e) => {
            e.preventDefault()
            onyoutube(yt)
          }}
        >
          <label for="yt-input" class="muted">{t('ui.yt.or_paste')}</label>
          <div class="row">
            <input id="yt-input" class="val" bind:value={yt} placeholder={t('ui.yt.placeholder')} />
            <button class="secondary" type="submit">{t('ui.yt.find')}</button>
          </div>
        </form>
      </div>
    {/if}
  {/if}
</section>
