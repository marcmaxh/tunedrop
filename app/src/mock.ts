// Stand-in backend for running the UI in a normal browser (development,
// screenshots). Never used inside the real app.
import type { AppInfo, Music, Preview, Profile, Review, Summary } from './api'

const builtIns: Profile[] = [
  { id: 'mp3-best', name: 'MP3 best (V0)', built_in: true, is_default: true, destination: { type: 'itunes' },
    target: { format: 'mp3', quality: { type: 'vbr', value: 'v0' }, advanced: { flac_compression: 5, dsd_high_rate: false } } },
  { id: 'apple-lossless', name: 'Apple Lossless', built_in: true, is_default: false, destination: { type: 'itunes' },
    target: { format: 'alac', quality: { type: 'lossless', value: 'match_source' }, advanced: { flac_compression: 5, dsd_high_rate: false } } },
  { id: 'mp3-smaller', name: 'MP3 smaller (V2)', built_in: true, is_default: false, destination: { type: 'itunes' },
    target: { format: 'mp3', quality: { type: 'vbr', value: 'v2' }, advanced: { flac_compression: 5, dsd_high_rate: false } } },
]

const cd = { key: 'quality.cd' }
const music: Music = {
  track_count: 0,
  problems: [],
  albums: [],
}

const sample: Music = {
  track_count: 7,
  problems: [{ file: 'scan.flac', path: '/music/scan.flac', message: { key: 'error.probe_failed' } }],
  albums: [
    {
      id: 0, key: 'kob', lookup: { state: 'none', needs_review: false, reviewed: false }, title: 'Kind of Blue', artist: 'Miles Davis', year: 1959, folder: '/music/Kind of Blue', quality: cd, missing_tags: false,
      tracks: ['So What', 'Freddie Freeloader', 'Blue in Green', 'All Blues', 'Flamenco Sketches'].map((title, i) => ({
        id: i, title, artist: 'Miles Davis', number: i + 1, disc: 1, duration: [562, 586, 337, 693, 566][i], quality: cd, file: `0${i + 1}.flac`, split: null, maybe_album: false,
      })),
    },
    {
      id: 7, key: 'one', lookup: { state: 'none', needs_review: false, reviewed: false }, title: 'Abbey Road', artist: 'The Beatles', year: 1969,
      folder: '/music/Abbey Road', quality: cd, missing_tags: false,
      tracks: [{ id: 7, title: 'Abbey Road', artist: 'The Beatles', number: null, disc: null, duration: 2836, quality: cd, file: 'Abbey Road.flac',
        split: { source: 'cue_sheet', reliable: true, enabled: true, songs: [
          { start: 0, title: 'Come Together', duration: 259 }, { start: 259, title: 'Something', duration: 182 },
          { start: 441, title: 'Maxwell\'s Silver Hammer', duration: 207 } ] }, maybe_album: false }],
    },
    {
      id: 8, key: 'concert', lookup: { state: 'none', needs_review: false, reviewed: false }, title: 'Concert', artist: null, year: null,
      folder: '/music/Concert', quality: cd, missing_tags: true,
      tracks: [{ id: 8, title: 'concert', artist: null, number: null, disc: null, duration: 3720, quality: cd, file: 'concert.flac', split: null, maybe_album: true }],
    },
    {
      id: 5, key: 'live', lookup: { state: 'found', needs_review: true, reviewed: false }, title: 'Live at the Concertgebouw', artist: null, year: null, folder: '/music/Live', quality: { key: 'quality.hires' }, missing_tags: true,
      tracks: [
        { id: 5, title: 'Track 1', artist: null, number: null, disc: null, duration: 1312, quality: { key: 'quality.hires' }, file: 'Track 1.dsf', split: null, maybe_album: false },
        { id: 6, title: 'Track 2', artist: null, number: null, disc: null, duration: 1504, quality: { key: 'quality.hires' }, file: 'Track 2.dsf', split: null, maybe_album: false },
      ],
    },
  ],
}

const downloads = [
  { name: 'Neil Diamond - 1972 - Hot August Night [FLAC]', songs: 22, inside: '' },
  { name: 'Neil Diamond - Moods (1972)', songs: 12, inside: '' },
  { name: 'Neil Diamond - Tap Root Manuscript', songs: 11, inside: 'Van Marc' },
  { name: 'neil_diamond-beautiful_noise-1976', songs: 11, inside: '' },
  { name: 'The Very Best of Neil Diamond (Remastered)', songs: 23, inside: '' },
  { name: 'Miles Davis - Kind of Blue', songs: 5, inside: '' },
].map((h) => ({ ...h, folder: true, path: `/downloads/${h.name}` }))
  .concat({ name: 'Neil Diamond - Sweet Caroline.mp3', songs: 1, inside: '', folder: false, path: '/downloads/Neil Diamond - Sweet Caroline.mp3' })

let current = music
let profiles = builtIns
let itunesFolder: string | null = null
let itunesOn = true
let convertedOnce = false
let failOnce = true

function info(): AppInfo {
  return { version: '0.1.0', itunes_supported: true, profiles, save_folder: 'C:\\Users\\Dad\\Music\\Tunedrop', itunes_folder: itunesFolder, itunes_picker_start: 'C:\\Users\\Dad\\Music\\iTunes\\iTunes Media', pick_start: 'C:\\Users\\Dad\\Downloads', music: current, ffmpeg_ok: true }
}

function preview(): Preview {
  const ids = current.albums.flatMap((a) => a.tracks.map((t) => t.id))
  return {
    tracks: ids.map((id) => ({ id, summary: { key: 'plan.cbr', params: { format: 'MP3', kbps: '320' } }, notes: [], refused: false, conflict: false })),
    notes: ids.length > 5 ? [{ key: 'note.dsd', params: { khz: '44.1' } }] : [],
    refused: 0,
    conflicts: 0,
    already_added: itunesOn && convertedOnce ? ids.length : 0,
    destination: itunesOn ? (itunesFolder ? { type: 'itunes', path: itunesFolder } : { type: 'itunes_not_set', fallback: 'C:\\Users\\Dad\\Music\\Tunedrop' }) : { type: 'folder', path: 'C:\\Users\\Dad\\Music\\Tunedrop' },
    itunes_option: { on: itunesOn, possible: true, folder: itunesFolder },
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

export async function mock(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case 'app_info':
      return info()
    case 'add_paths':
      await sleep(600)
      current = sample
      return current
    case 'search_downloads': {
      await sleep(150)
      const words = (args.query as string).toLowerCase().split(/\s+/)
      const hits = downloads.filter((h) => words.every((w) => `${h.inside} ${h.name}`.toLowerCase().includes(w)))
      return { hits, more: 0 }
    }
    case 'clear':
      current = music
      return current
    case 'remove_album':
      current = { ...current, albums: current.albums.filter((a) => !a.tracks.some((t) => (args.trackIds as number[]).includes(t.id))) }
      return current
    case 'album_cover':
      return args.trackId === 0
        ? 'data:image/svg+xml;utf8,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="240" height="240"><rect width="240" height="240" fill="#1d3557"/><text x="120" y="135" font-size="28" fill="#f1faee" text-anchor="middle" font-family="sans-serif">Kind of Blue</text></svg>')
        : null
    case 'preview':
      return preview()
    case 'convert': {
      const ids = current.albums.flatMap((a) => a.tracks.map((t) => t.id))
      const emit = (window as any).__mockConvert
      for (const id of ids) {
        emit?.({ type: 'started', id })
        for (let f = 0.25; f < 1; f += 0.25) {
          await sleep(120)
          emit?.({ type: 'progress', id, fraction: f })
        }
        emit?.({ type: 'finished', id, outcome: { type: 'done', path: '', notes: [] } })
      }
      convertedOnce = true
      const s: Summary = { done: ids.length, failed: 0, skipped: 0, cancelled: false, folder: 'C:\\Users\\Dad\\Music\\Tunedrop', failures: [], itunes: itunesOn ? { running: false, added: 0, not_added: [], pending: ids.length } : null }
      return s
    }
    case 'choose_itunes_folder':
      itunesFolder = (args.path as string) + '\\Automatically Add to iTunes'
      return info()
    case 'set_add_to_itunes':
      itunesOn = args.on as boolean
      return info()
    case 'split_suggest':
      await sleep(500)
      return { source: 'silence', reliable: false, duration: 3720, songs: [
        { start: 0, title: null, duration: 0 }, { start: 412.75, title: null, duration: 0 }, { start: 901.25, title: null, duration: 0 } ] }
    case 'youtube_listen':
      if (!args.id) return null
      await sleep(600)
      return 'data:audio/wav;base64,UklGRiQAAABXQVZFZm10IBAAAAABAAEARKwAAIhYAQACABAAZGF0YQAAAAA='
    case 'youtube_inspect':
      await sleep(700)
      if ((args.input as string).includes('watch'))
        return {
          kind: 'video', title: 'Kalle Ruuskanen - Lost Tapes (Full Album)', channel: 'vinylrips', select_all: true, downloaded: ['v0'], songs: 9,
          offers: [{ choice: 'aac', kbps: 129 }, { choice: 'best', kbps: 141 }],
          entries: [{ id: 'v0', url: '', title: 'Kalle Ruuskanen - Lost Tapes (Full Album)', duration: 2460, channel: 'vinylrips' }],
        }
      return {
        kind: 'album', title: 'Lost Tapes 1974', channel: 'Kalle Ruuskanen', select_all: true, downloaded: ['v1'], songs: 0,
        offers: [{ choice: 'aac', kbps: null }, { choice: 'best', kbps: null }],
        entries: ['Iltalaulu', 'Satama', 'Pohjoinen tuuli', 'Kesäyö'].map((title, i) => ({ id: `v${i}`, url: '', title, duration: 180 + i * 37, channel: 'Kalle Ruuskanen' })),
      }
    case 'youtube_download': {
      const ids = args.ids as string[]
      const failed: [string, { key: string }][] = []
      for (const id of ids) {
        if (failOnce && id === 'v2') {
          failOnce = false
          failed.push([id, { key: 'error.youtube_failed' }])
          ;(window as any).__mockYt?.({ type: 'failed', id, message: { key: 'error.youtube_failed' } })
          continue
        }
        for (let f = 0.2; f <= 1; f += 0.2) { await sleep(80); (window as any).__mockYt?.({ type: 'progress', id, fraction: f }) }
        ;(window as any).__mockYt?.({ type: 'done', id })
      }
      current = sample
      return { music: current, done: ids.length - failed.length, failed, cancelled: false }
    }
    case 'review':
      return reviewSample
    case 'release_cover':
      return 'data:image/svg+xml;utf8,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="240" height="240"><rect width="240" height="240" fill="#6d2e46"/><text x="120" y="130" font-size="22" fill="#fff" text-anchor="middle" font-family="sans-serif">Live 1975</text></svg>')
    case 'apply_review':
    case 'skip_review':
      current = { ...current, albums: current.albums.map((a) => (a.key === args.key ? { ...a, lookup: { ...a.lookup, needs_review: false, reviewed: true } } : a)) }
      return current
    case 'set_default_profile':
      profiles = profiles.map((p) => ({ ...p, is_default: p.id === args.id }))
      return info()
    default:
      return info()
  }
}

const empty = { title: null, artist: null, album: null, album_artist: null, track: null, track_total: null, disc: null, disc_total: null, year: null, genre: null, compilation: false }
const reviewSample: Review = {
  key: 'live',
  title: 'Live at the Concertgebouw',
  editions: [
    { id: 'e1', title: 'Live at the Concertgebouw', artist: 'Keith Jarrett', year: 1975, date: '1975-11-01', country: 'NL', format: '2×Vinyl', label: 'ECM', tracks: 2, score: 92 },
    { id: 'e2', title: 'Live at the Concertgebouw', artist: 'Keith Jarrett', year: 1975, date: '2008-03-14', country: 'DE', format: 'SACD', label: 'ECM', tracks: 2, score: 85 },
  ],
  selected: 'e1',
  album_rows: [
    { field: 'album', current: null, proposed: 'Live at the Concertgebouw', preselected: true },
    { field: 'album_artist', current: null, proposed: 'Keith Jarrett', preselected: true },
    { field: 'year', current: null, proposed: '1975', preselected: true },
    { field: 'genre', current: null, proposed: 'Jazz', preselected: true },
  ],
  album_current: [['album', null], ['album_artist', null], ['year', null], ['genre', null], ['compilation', null]],
  tracks: [
    { id: 5, file: 'Track 1.dsf', current: { ...empty, title: 'Track 1' }, rows: [
      { field: 'track', current: null, proposed: '1', preselected: true },
      { field: 'title', current: 'Track 1', proposed: 'Part I', preselected: false },
      { field: 'artist', current: null, proposed: 'Keith Jarrett', preselected: true },
    ] },
    { id: 6, file: 'Track 2.dsf', current: { ...empty, title: 'Track 2' }, rows: [
      { field: 'track', current: null, proposed: '2', preselected: true },
      { field: 'title', current: 'Track 2', proposed: 'Part II', preselected: false },
      { field: 'artist', current: null, proposed: 'Keith Jarrett', preselected: true },
    ] },
  ],
  cover_current: null,
  cover_proposed: true,
  lookup: 'found',
}
