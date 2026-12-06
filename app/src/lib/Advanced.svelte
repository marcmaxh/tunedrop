<script lang="ts">
  import { api, confirmDialog, pickFolder, type AppInfo, type OutputFormat, type Profile, type Quality } from '../api'
  import { untrack } from 'svelte'
  import { t, type Message } from '../i18n'

  let {
    info,
    onclose,
    onchange,
    onerror,
  }: { info: AppInfo; onclose: () => void; onchange: (i: AppInfo) => void; onerror: (e: unknown) => void } = $props()

  const formats: { id: OutputFormat; name: string }[] = [
    { id: 'mp3', name: 'MP3' },
    { id: 'aac', name: 'AAC' },
    { id: 'alac', name: 'Apple Lossless' },
    { id: 'flac', name: 'FLAC' },
    { id: 'wav', name: 'WAV' },
    { id: 'aiff', name: 'AIFF' },
  ]

  function qualities(f: OutputFormat): { q: Quality; label: string }[] {
    const cbr = (k: number): { q: Quality; label: string } => ({ q: { type: 'cbr', value: k }, label: t('ui.q.cbr', { kbps: k }) })
    if (f === 'mp3')
      return [cbr(320), { q: { type: 'vbr', value: 'v0' }, label: t('ui.q.v0') }, { q: { type: 'vbr', value: 'v2' }, label: t('ui.q.v2') }, cbr(192), cbr(128)]
    if (f === 'aac') return [cbr(256), cbr(192), cbr(128)]
    return [
      { q: { type: 'lossless', value: 'match_source' }, label: t('ui.q.match') },
      { q: { type: 'lossless', value: 'cd_quality' }, label: t('ui.q.cd') },
    ]
  }

  let name = $state('')
  let format = $state<OutputFormat>('mp3')
  let qualityIndex = $state(0)
  let flacCompression = $state(5)
  let dsdHighRate = $state(false)
  // Initial choice only; the user picks from here.
  let dest = $state<'itunes' | 'usual' | 'own'>(untrack(() => (info.itunes_supported ? 'itunes' : 'usual')))
  let ownFolder = $state<string | null>(null)
  let renaming = $state<string | null>(null)
  let newName = $state('')

  const options = $derived(qualities(format))

  async function run(p: Promise<AppInfo>) {
    try {
      onchange(await p)
      return true
    } catch (e) {
      onerror(e as Message)
      return false
    }
  }

  async function create() {
    const target = {
      format,
      quality: options[Math.min(qualityIndex, options.length - 1)].q,
      advanced: { flac_compression: flacCompression, dsd_high_rate: dsdHighRate },
    }
    const destination =
      dest === 'own' && ownFolder
        ? ({ type: 'folder', path: ownFolder } as const)
        : dest === 'itunes' && format !== 'flac'
          ? ({ type: 'itunes' } as const)
          : null
    const ok = await run(api.saveProfile({ name, target, destination }))
    if (ok) {
      name = ''
      ownFolder = null
    }
  }

  async function remove(p: Profile) {
    if (await confirmDialog(t('ui.delete_confirm', { name: p.name }))) run(api.deleteProfile(p.id))
  }

  async function rename(p: Profile) {
    if (await run(api.renameProfile(p.id, newName))) renaming = null
  }

  async function chooseOwnFolder() {
    const f = await pickFolder()
    if (f) {
      ownFolder = f
      dest = 'own'
    }
  }

  function where(p: Profile): string {
    const d = p.destination
    if (d?.type === 'folder') return d.path
    if (d?.type === 'itunes' && info.itunes_supported && p.target.format !== 'flac') return t('ui.add_to_itunes')
    return info.save_folder
  }

  async function chooseFolder() {
    const f = await pickFolder()
    if (f) run(api.setSaveFolder(f))
  }
</script>

<div class="overlay" role="presentation" onclick={(e) => e.target === e.currentTarget && onclose()}>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="adv-title">
    <header class="row">
      <h1 id="adv-title">{t('ui.advanced')}</h1>
      <div class="spacer"></div>
      <button class="link" onclick={onclose} aria-label={t('ui.back')}>✕</button>
    </header>
    <p class="muted">{t('ui.advanced_intro')}</p>

    <h2>{t('ui.your_choices')}</h2>
    <ul class="profiles">
      {#each info.profiles as p (p.id)}
        <li class="row">
          {#if renaming === p.id}
            <input bind:value={newName} aria-label={t('ui.name')} />
            <button class="secondary" onclick={() => rename(p)}>{t('ui.save')}</button>
            <button class="link" onclick={() => (renaming = null)}>{t('ui.back')}</button>
          {:else}
            <span class="pname">{p.name}</span>
            <span class="muted small where">{where(p)}</span>
            {#if p.is_default}<span class="badge">{t('ui.default_badge')}</span>{/if}
            <div class="spacer"></div>
            {#if !p.is_default}<button class="link" onclick={() => run(api.setDefaultProfile(p.id))}>{t('ui.make_default')}</button>{/if}
            {#if !p.built_in}
              <button class="link" onclick={() => ((renaming = p.id), (newName = p.name))}>{t('ui.rename')}</button>
              <button class="link danger" onclick={() => remove(p)}>{t('ui.delete')}</button>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>

    <h2>{t('ui.new_choice')}</h2>
    <div class="form">
      <label>{t('ui.format')}
        <select bind:value={format} onchange={() => (qualityIndex = 0)}>
          {#each formats as f}<option value={f.id}>{f.name}</option>{/each}
        </select>
      </label>
      <label>{t('ui.quality')}
        <select bind:value={qualityIndex}>
          {#each options as o, i}<option value={i}>{o.label}</option>{/each}
        </select>
      </label>
      {#if format === 'flac'}
        <label>{t('ui.flac_compression')}
          <input type="number" min="0" max="8" bind:value={flacCompression} />
        </label>
        <p class="muted small">{t('ui.not_itunes')}</p>
      {/if}
      {#if format === 'alac' || format === 'flac' || format === 'wav' || format === 'aiff'}
        <label class="check"><input type="checkbox" bind:checked={dsdHighRate} /> {t('ui.dsd_high_rate')}</label>
      {/if}
      <fieldset class="dest">
        <legend>{t('ui.goes_to')}</legend>
        {#if info.itunes_supported && format !== 'flac'}
          <label class="check"><input type="radio" bind:group={dest} value="itunes" /> {t('ui.add_to_itunes')}</label>
        {/if}
        <label class="check"><input type="radio" bind:group={dest} value="usual" /> {t('ui.usual_folder', { path: info.save_folder })}</label>
        <label class="check">
          <input type="radio" bind:group={dest} value="own" disabled={!ownFolder} />
          {ownFolder ?? t('ui.own_folder')}
          <button class="secondary small" onclick={chooseOwnFolder}>{t('ui.change')}</button>
        </label>
      </fieldset>
      <label>{t('ui.name')}
        <input bind:value={name} />
      </label>
      <button class="primary" onclick={create} disabled={!name.trim()}>{t('ui.save')}</button>
    </div>

    <h2>{t('ui.pick_folder')}</h2>
    <div class="row">
      <code class="path">{info.pick_start}</code>
      <button
        class="secondary"
        onclick={async () => {
          const f = await pickFolder(info.pick_start)
          if (f) run(api.setPickFolder(f))
        }}>{t('ui.change')}</button
      >
    </div>

    <h2>{t('ui.save_folder')}</h2>
    <div class="row">
      <code class="path">{info.save_folder}</code>
      <button class="secondary" onclick={chooseFolder}>{t('ui.change')}</button>
    </div>
  </div>
</div>
