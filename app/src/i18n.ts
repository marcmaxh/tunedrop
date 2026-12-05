// All text comes from i18n/<lang>.json, shared with the Rust core.
import en from '../../i18n/en.json'

export type Message = { key: string; params?: Record<string, string> }

const table: Record<string, string> = en

export function t(key: string, params: Record<string, string | number> = {}): string {
  let s = table[key] ?? key
  for (const [k, v] of Object.entries(params)) s = s.replaceAll(`{${k}}`, String(v))
  return s
}

export function tm(m: Message): string {
  return t(m.key, m.params ?? {})
}

export function songs(n: number): string {
  return n === 1 ? t('ui.song') : t('ui.songs', { count: n })
}

export function duration(secs: number): string {
  const s = Math.round(secs)
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const r = String(s % 60).padStart(2, '0')
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`
}
