// Typed calls into the Rust backend. Outside Tauri (plain browser, for
// development and screenshots) a small mock stands in.
import type { Message } from './i18n'

export type OutputFormat = 'mp3' | 'aac' | 'alac' | 'flac' | 'wav' | 'aiff'
export type Quality =
  | { type: 'cbr'; value: number }
  | { type: 'vbr'; value: 'v0' | 'v2' }
  | { type: 'lossless'; value: 'match_source' | 'cd_quality' }
export type Target = {
  format: OutputFormat
  quality: Quality
  advanced: { flac_compression: number; dsd_high_rate: boolean }
}
export type Destination = { type: 'itunes' } | { type: 'folder'; path: string }
export type Profile = {
  id: string
  name: string
  built_in: boolean
  target: Target
  destination: Destination | null
  is_default: boolean
}
export type Track = {
  id: number
  title: string
  artist: string | null
  number: number | null
  disc: number | null
  duration: number
  quality: Message
  file: string
  split: SplitInfo | null
  maybe_album: boolean
}
export type SplitSource = 'cue_sheet' | 'chapters' | 'music_brainz' | 'silence' | 'manual'
export type Song = { start: number; title: string | null; duration: number }
export type SplitInfo = { source: SplitSource; reliable: boolean; enabled: boolean; songs: Song[] }
export type SplitEditor = { source: SplitSource; reliable: boolean; duration: number; songs: Song[] }
export type LookupState = 'none' | 'searching' | 'found' | 'no_match' | 'failed'
export type Album = {
  id: number
  key: string
  lookup: { state: LookupState; needs_review: boolean; reviewed: boolean }
  title: string
  artist: string | null
  year: number | null
  folder: string
  quality: Message | null
  tracks: Track[]
  missing_tags: boolean
}
export type Music = {
  albums: Album[]
  problems: { file: string; path: string; message: Message }[]
  track_count: number
}
export type AppInfo = {
  version: string
  itunes_supported: boolean
  profiles: Profile[]
  save_folder: string
  pick_start: string
  itunes_folder: string | null
  itunes_picker_start: string
  music: Music
  ffmpeg_ok: boolean
}
export type DestinationView =
  | { type: 'itunes'; path: string }
  | { type: 'itunes_not_set'; fallback: string }
  | { type: 'folder'; path: string }
export type Preview = {
  tracks: { id: number; summary: Message; notes: Message[]; refused: boolean; conflict: boolean }[]
  notes: Message[]
  refused: number
  conflicts: number
  /** Added to iTunes before (not counting `conflicts`). */
  already_added: number
  destination: DestinationView
  /** Absent where iTunes doesn't exist (Linux). */
  itunes_option: { on: boolean; possible: boolean; folder: string | null } | null
}
export type OnConflict = 'skip' | 'keep_both' | 'replace'
export type Outcome =
  | { type: 'done'; path: string; notes: Message[] }
  | { type: 'skipped'; reason: Message }
  | { type: 'failed'; error: Message; detail: string }
  | { type: 'cancelled' }
export type ConvertEvent =
  | { type: 'analysing'; id: number }
  | { type: 'started'; id: number }
  | { type: 'progress'; id: number; fraction: number }
  | { type: 'finished'; id: number; outcome: Outcome }
export type Summary = {
  done: number
  failed: number
  skipped: number
  cancelled: boolean
  folder: string
  failures: { file: string; message: Message }[]
  itunes: { running: boolean; added: number; not_added: string[]; pending: number } | null
}

export type Field =
  | 'title' | 'artist' | 'album' | 'album_artist' | 'track' | 'track_total'
  | 'disc' | 'disc_total' | 'year' | 'genre' | 'compilation'
export type TagSet = {
  title: string | null
  artist: string | null
  album: string | null
  album_artist: string | null
  track: number | null
  track_total: number | null
  disc: number | null
  disc_total: number | null
  year: number | null
  genre: string | null
  compilation: boolean
}
export type FieldRow = { field: Field; current: string | null; proposed: string | null; preselected: boolean }
export type Edition = {
  id: string
  title: string
  artist: string | null
  year: number | null
  date: string | null
  country: string | null
  format: string
  label: string | null
  tracks: number
  score: number
}
export type Review = {
  key: string
  title: string
  editions: Edition[]
  selected: string | null
  album_rows: FieldRow[]
  album_current: [Field, string | null][]
  tracks: { id: number; file: string; current: TagSet; rows: FieldRow[] }[]
  cover_current: string | null
  cover_proposed: boolean
  lookup: LookupState
}

export type YtKind = 'video' | 'playlist' | 'album' | 'channel' | 'search'
export type YtChoice = 'aac' | 'best'
export type YtEntry = { id: string; url: string; title: string; duration: number | null; channel: string | null }
export type YtFound = {
  kind: YtKind
  title: string
  channel: string | null
  entries: YtEntry[]
  offers: { choice: YtChoice; kbps: number | null }[]
  select_all: boolean
  /** Ids of videos downloaded before. */
  downloaded: string[]
  /** A full-album video: how many songs it will be split into. */
  songs: number
}
export type YtEvent =
  | { type: 'progress'; id: string; fraction: number }
  | { type: 'done'; id: string }
  | { type: 'failed'; id: string; message: Message }
export type YtResult = { music: Music; done: number; failed: [string, Message][]; cancelled: boolean }

export type DownloadHit = { path: string; name: string; folder: boolean; songs: number; inside: string }
export type DownloadsFound = { hits: DownloadHit[]; more: number }

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

async function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!inTauri) return (await import('./mock')).mock(cmd, args) as Promise<T>
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<T>(cmd, args)
}

export const api = {
  appInfo: () => call<AppInfo>('app_info'),
  addPaths: (paths: string[]) => call<Music>('add_paths', { paths }),
  /** Null when a newer search replaced this one. */
  searchDownloads: (query: string) => call<DownloadsFound | null>('search_downloads', { query }),
  removeAlbum: (trackIds: number[]) => call<Music>('remove_album', { trackIds }),
  clear: () => call<Music>('clear'),
  albumCover: (trackId: number) => call<string | null>('album_cover', { trackId }),
  preview: (profileId: string) => call<Preview>('preview', { profileId }),
  convert: (profileId: string, onConflict: OnConflict) => call<Summary>('convert', { profileId, onConflict }),
  cancel: () => call<void>('cancel'),
  openFolder: (path: string) => call<void>('open_folder', { path }),
  saveProfile: (profile: { name: string; target: Target; destination: Destination | null }) =>
    call<AppInfo>('save_profile', { profile }),
  renameProfile: (id: string, name: string) => call<AppInfo>('rename_profile', { id, name }),
  deleteProfile: (id: string) => call<AppInfo>('delete_profile', { id }),
  setDefaultProfile: (id: string) => call<AppInfo>('set_default_profile', { id }),
  setSaveFolder: (path: string) => call<AppInfo>('set_save_folder', { path }),
  saveReport: (path: string) => call<void>('save_report', { path }),
  setAddToItunes: (profileId: string, on: boolean) => call<AppInfo>('set_add_to_itunes', { profileId, on }),
  setProfileFolder: (profileId: string, path: string) => call<AppInfo>('set_profile_folder', { profileId, path }),
  setPickFolder: (path: string) => call<AppInfo>('set_pick_folder', { path }),
  chooseItunesFolder: (path: string, force: boolean) => call<AppInfo>('choose_itunes_folder', { path, force }),
  review: (key: string, edition: string | null) => call<Review>('review', { key, edition }),
  applyReview: (key: string, tracks: { id: number; tags: TagSet }[], coverFrom: string | null) =>
    call<Music>('apply_review', { key, tracks, coverFrom }),
  skipReview: (key: string) => call<Music>('skip_review', { key }),
  releaseCover: (id: string) => call<string | null>('release_cover', { id }),
  splitSuggest: (trackId: number) => call<SplitEditor>('split_suggest', { trackId }),
  splitApply: (trackId: number, songs: Song[]) => call<Music>('split_apply', { trackId, songs }),
  splitDisable: (trackId: number) => call<Music>('split_disable', { trackId }),
  splitPreview: (trackId: number, at: number) => call<string>('split_preview', { trackId, at }),
  youtubeInspect: (input: string) => call<YtFound>('youtube_inspect', { input }),
  youtubeDownload: (ids: string[], choice: YtChoice) => call<YtResult>('youtube_download', { ids, choice }),
  youtubeCancel: () => call<void>('youtube_cancel'),
  /** A clip as a data URL; null when stopped or replaced by another. No id: stop loading. */
  youtubeListen: (id: string | null) => call<string | null>('youtube_listen', { id }),
}

/** YouTube download progress and one-time setup steps. */
export async function onYoutube(onEvent: (e: YtEvent) => void, onSetup: (step: string) => void) {
  if (!inTauri) {
    ;(window as any).__mockYt = onEvent
    return () => {}
  }
  const { listen } = await import('@tauri-apps/api/event')
  const a = await listen<YtEvent>('youtube', (e) => onEvent(e.payload))
  const b = await listen<string>('youtube-setup', (e) => onSetup(e.payload))
  return () => {
    a()
    b()
  }
}

/** Fired when an album lookup finishes (or details were applied). */
export async function onMetadata(handler: () => void): Promise<() => void> {
  if (!inTauri) {
    ;(window as any).__mockMetadata = handler
    return () => {}
  }
  const { listen } = await import('@tauri-apps/api/event')
  return listen('metadata', () => handler())
}

/** Fired when converting is done and Tunedrop waits for iTunes to take the songs. */
export async function onItunesWait(handler: () => void): Promise<() => void> {
  if (!inTauri) return () => {}
  const { listen } = await import('@tauri-apps/api/event')
  return listen('itunes-wait', () => handler())
}

export async function onConvertEvent(handler: (e: ConvertEvent) => void): Promise<() => void> {
  if (!inTauri) {
    ;(window as any).__mockConvert = handler
    return () => {}
  }
  const { listen } = await import('@tauri-apps/api/event')
  return listen<ConvertEvent>('convert', (e) => handler(e.payload))
}

/** Native drag & drop: real file paths, plus hover state. */
export async function onDrop(handlers: { hover: (on: boolean) => void; drop: (paths: string[]) => void }) {
  if (!inTauri) return () => {}
  const { getCurrentWebview } = await import('@tauri-apps/api/webview')
  return getCurrentWebview().onDragDropEvent((e) => {
    const p = e.payload
    if (p.type === 'enter' || p.type === 'over') handlers.hover(true)
    else if (p.type === 'leave') handlers.hover(false)
    else if (p.type === 'drop') {
      handlers.hover(false)
      if (p.paths.length) handlers.drop(p.paths)
    }
  })
}

/** Song/folder picker; always opens in `start` (not wherever it was last). */
export async function pickFiles(folder: boolean, start?: string): Promise<string[]> {
  if (!inTauri) return ['/music/Album']
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ multiple: !folder, directory: folder, defaultPath: start })
  if (!r) return []
  return Array.isArray(r) ? r : [r]
}

export async function pickFolder(start?: string): Promise<string | null> {
  if (!inTauri) return start ?? null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const r = await open({ directory: true, defaultPath: start })
  return typeof r === 'string' ? r : null
}

export async function pickReportPath(name: string): Promise<string | null> {
  if (!inTauri) return null
  const { save } = await import('@tauri-apps/plugin-dialog')
  return save({ defaultPath: `${name}.zip`, filters: [{ name: 'Zip', extensions: ['zip'] }] })
}

export async function confirmDialog(text: string): Promise<boolean> {
  if (!inTauri) return window.confirm(text)
  const { ask } = await import('@tauri-apps/plugin-dialog')
  return ask(text, { title: 'Tunedrop', kind: 'warning' })
}
