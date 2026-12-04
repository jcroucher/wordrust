// The visual editor's model (M6, E16a-05 to E16a-07): the draft as parsed
// declared data (templates, tokens, overrides), the edits the editor makes,
// the undo history, and a contrast check for colour tokens. No Vue and no
// fetch here, so it is unit-tested directly.
//
// The editor never edits template source (C7): only JSON templates (section
// lists and their settings), tokens.json and overrides.json.

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }

export interface BlockJson {
  id: string
  type: string
  settings?: Record<string, Json>
}

export interface SectionJson {
  id: string
  type: string
  settings?: Record<string, Json>
  blocks?: BlockJson[]
}

export interface TemplateJson {
  layout?: string
  sections: SectionJson[]
}

/** id → breakpoint (`base`, `md`, …) → property → value. */
export type Overrides = Record<string, Record<string, Record<string, string>>>

export interface OverridesFile {
  format: 1
  overrides: Overrides
}

export interface DesignState {
  templates: Record<string, TemplateJson>
  tokens: Record<string, Json>
  overrides: OverridesFile
}

export type Region = 'header' | 'main' | 'footer'

export interface SettingDef {
  key: string
  type: string
  label: string
  default?: Json
  min?: number | null
  max?: number | null
  options?: string[] | null
}

export interface SectionTypeDef {
  type: string
  name: string
  description?: string | null
  region: Region
  pages: boolean
  settings: SettingDef[]
  blocks: { allowed: string[]; max: number | null }
}

export interface BlockTypeDef {
  type: string
  name: string
  description?: string | null
  settings: SettingDef[]
}

/** `GET /editor` → `view`. */
export interface EditorView {
  theme: { id: string; name: string; version: string }
  templates: Record<string, TemplateJson>
  cms_ids: string[]
  types: { sections: SectionTypeDef[]; blocks: BlockTypeDef[] }
  tokens: Record<string, Json>
  token_names: string[]
  overrides: OverridesFile
  orphans: string[]
  breakpoints: { name: string; width: string }[]
  properties: string[]
  stylesheet: string
  live_files: Record<string, string>
}

const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T

/** The state an editor view describes (draft laid over the live theme). */
export function stateOf(view: EditorView): DesignState {
  return {
    templates: clone(view.templates),
    tokens: clone(view.tokens),
    overrides: clone(view.overrides?.overrides ? view.overrides : { format: 1, overrides: {} }) as OverridesFile,
  }
}

/** Deep equality for JSON values (key order ignored). */
export function same(a: unknown, b: unknown): boolean {
  if (a === b) return true
  if (typeof a !== typeof b || a === null || b === null || typeof a !== 'object') return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  if (Array.isArray(a)) {
    const bb = b as unknown[]
    return a.length === bb.length && a.every((x, i) => same(x, bb[i]))
  }
  const ao = a as Record<string, unknown>
  const bo = b as Record<string, unknown>
  const ak = Object.keys(ao)
  return ak.length === Object.keys(bo).length && ak.every((k) => k in bo && same(ao[k], bo[k]))
}

const serialise = (v: unknown) => JSON.stringify(v, null, 2) + '\n'

function parseOr(text: string | undefined): unknown {
  if (text === undefined) return undefined
  try {
    return JSON.parse(text)
  } catch {
    return undefined
  }
}

/**
 * The draft's files: each declared-data file whose content differs from the
 * live theme's. Unchanged files are left out (the server drops them anyway),
 * so formatting never makes a file look edited.
 */
export function filesOf(state: DesignState, live: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [name, tpl] of Object.entries(state.templates)) {
    const path = `templates/${name}.json`
    if (!same(tpl, parseOr(live[path]))) out[path] = serialise(tpl)
  }
  if (!same(state.tokens, parseOr(live['tokens.json']))) out['tokens.json'] = serialise(state.tokens)
  const liveOverrides = (parseOr(live['overrides.json']) as OverridesFile | undefined) ?? { format: 1, overrides: {} }
  if (!same(pruned(state.overrides), pruned(liveOverrides))) out['overrides.json'] = serialise(pruned(state.overrides))
  return out
}

/** Overrides without empty breakpoints or ids. */
function pruned(file: OverridesFile): OverridesFile {
  const overrides: Overrides = {}
  for (const [id, bps] of Object.entries(file.overrides ?? {})) {
    const kept: Record<string, Record<string, string>> = {}
    for (const [bp, props] of Object.entries(bps)) if (Object.keys(props).length) kept[bp] = props
    if (Object.keys(kept).length) overrides[id] = kept
  }
  return { format: 1, overrides }
}

// ---- ids ------------------------------------------------------------------

/** The `data-cms-id` of a template's section (matches the renderer). */
export function sectionCmsId(template: string, region: Region, id: string): string {
  return region === 'main' ? `${template}/${id}` : `part/${id}`
}

export interface Selection {
  /** The `data-cms-id`. */
  cmsId: string
  template: string
  sectionId: string
  blockId?: string
}

/** Resolves a `data-cms-id` in `template` to its section (and block). */
export function resolve(state: DesignState, types: SectionTypeDef[], template: string, cmsId: string): Selection | null {
  const tpl = state.templates[template]
  if (!tpl) return null
  for (const s of tpl.sections) {
    const region = types.find((t) => t.type === s.type)?.region ?? 'main'
    const sid = sectionCmsId(template, region, s.id)
    if (cmsId === sid) return { cmsId, template, sectionId: s.id }
    for (const b of s.blocks ?? []) {
      if (cmsId === `${sid}/${b.id}`) return { cmsId, template, sectionId: s.id, blockId: b.id }
    }
  }
  return null
}

/** Templates that contain section `sectionId` of `type` (a part's users). */
export function templatesWith(state: DesignState, sectionId: string, type: string): string[] {
  return Object.entries(state.templates)
    .filter(([, t]) => t.sections.some((s) => s.id === sectionId && s.type === type))
    .map(([name]) => name)
    .sort()
}

// ---- edits (each returns a new state) ---------------------------------------

/** Sets a section setting (`undefined` restores the default). A part's
 * setting changes in every template that has the part. */
export function setSectionSetting(
  state: DesignState,
  types: SectionTypeDef[],
  template: string,
  sectionId: string,
  key: string,
  value: Json | undefined,
): DesignState {
  const next = clone(state)
  const section = next.templates[template]?.sections.find((s) => s.id === sectionId)
  if (!section) return state
  const region = types.find((t) => t.type === section.type)?.region ?? 'main'
  const targets = region === 'main' ? [template] : templatesWith(next, sectionId, section.type)
  for (const name of targets) {
    for (const s of next.templates[name].sections) {
      if (s.id !== sectionId || s.type !== section.type) continue
      const settings = { ...(s.settings ?? {}) }
      if (value === undefined) delete settings[key]
      else settings[key] = value
      if (Object.keys(settings).length) s.settings = settings
      else delete s.settings
    }
  }
  return next
}

/** Sets a block setting (in every template that has the section, for parts). */
export function setBlockSetting(
  state: DesignState,
  types: SectionTypeDef[],
  template: string,
  sectionId: string,
  blockId: string,
  key: string,
  value: Json | undefined,
): DesignState {
  const next = clone(state)
  const section = next.templates[template]?.sections.find((s) => s.id === sectionId)
  if (!section) return state
  const region = types.find((t) => t.type === section.type)?.region ?? 'main'
  const targets = region === 'main' ? [template] : templatesWith(next, sectionId, section.type)
  for (const name of targets) {
    for (const s of next.templates[name].sections) {
      if (s.id !== sectionId || s.type !== section.type) continue
      const block = s.blocks?.find((b) => b.id === blockId)
      if (!block) continue
      const settings = { ...(block.settings ?? {}) }
      if (value === undefined) delete settings[key]
      else settings[key] = value
      block.settings = settings
    }
  }
  return next
}

/** Moves a main-region section up (-1) or down (+1) among the template's
 * main sections. Header and footer stay where they are. */
export function moveSection(state: DesignState, types: SectionTypeDef[], template: string, sectionId: string, delta: -1 | 1): DesignState {
  const next = clone(state)
  const list = next.templates[template]?.sections
  if (!list) return state
  const isMain = (s: SectionJson) => (types.find((t) => t.type === s.type)?.region ?? 'main') === 'main'
  const at = list.findIndex((s) => s.id === sectionId)
  if (at < 0 || !isMain(list[at])) return state
  let to = at + delta
  while (to >= 0 && to < list.length && !isMain(list[to])) to += delta
  if (to < 0 || to >= list.length) return state
  const [moved] = list.splice(at, 1)
  list.splice(to, 0, moved)
  return next
}

/** A section id not used in the template: `<type>-<n>`. */
export function newSectionId(tpl: TemplateJson, type: string): string {
  const base = type.replace(/[^a-z0-9-]/g, '-').replace(/^-+/, '').slice(0, 56) || 'section'
  const taken = new Set(tpl.sections.map((s) => s.id))
  let n = 1
  while (taken.has(`${base}-${n}`)) n++
  return `${base}-${n}`
}

/** Adds a main-region section of `type` after `afterId` (or at the end of
 * the main region). Returns the new state and the new section's id. */
export function addSection(
  state: DesignState,
  types: SectionTypeDef[],
  template: string,
  type: string,
  afterId?: string,
): { state: DesignState; id: string } {
  const next = clone(state)
  const tpl = next.templates[template]
  if (!tpl) return { state, id: '' }
  const id = newSectionId(tpl, type)
  const region = (x: SectionJson) => types.find((t) => t.type === x.type)?.region ?? 'main'
  // After `afterId`; else after the last main section; else before the
  // footer; else at the end.
  let at = afterId ? tpl.sections.findIndex((x) => x.id === afterId) + 1 : 0
  if (at <= 0) at = tpl.sections.map(region).lastIndexOf('main') + 1
  if (at <= 0) {
    const footer = tpl.sections.findIndex((x) => region(x) === 'footer')
    at = footer >= 0 ? footer : tpl.sections.length
  }
  tpl.sections.splice(at, 0, { id, type })
  return { state: next, id }
}

/** Removes a main-region section (parts can't be removed from one template). */
export function removeSection(state: DesignState, types: SectionTypeDef[], template: string, sectionId: string): DesignState {
  const next = clone(state)
  const list = next.templates[template]?.sections
  const s = list?.find((x) => x.id === sectionId)
  if (!list || !s || (types.find((t) => t.type === s.type)?.region ?? 'main') !== 'main') return state
  list.splice(list.indexOf(s), 1)
  return next
}

/** Sets (or, with `null`/empty, clears) one override. */
export function setOverride(state: DesignState, cmsId: string, breakpoint: string, property: string, value: string | null): DesignState {
  const next = clone(state)
  const byBp = { ...(next.overrides.overrides[cmsId] ?? {}) }
  const props = { ...(byBp[breakpoint] ?? {}) }
  if (value === null || value.trim() === '') delete props[property]
  else props[property] = value.trim()
  if (Object.keys(props).length) byBp[breakpoint] = props
  else delete byBp[breakpoint]
  if (Object.keys(byBp).length) next.overrides.overrides[cmsId] = byBp
  else delete next.overrides.overrides[cmsId]
  return next
}

/** Deletes every override of an id (an orphan, say). */
export function clearOverrides(state: DesignState, cmsId: string): DesignState {
  const next = clone(state)
  delete next.overrides.overrides[cmsId]
  return next
}

/**
 * The value that applies to `property` at `breakpoint`, mobile-first: the
 * breakpoint's own value, else the nearest narrower one's, else `base`.
 * `from` says where it came from (`null`: the theme's own CSS).
 */
export function effective(
  overrides: Overrides,
  breakpoints: { name: string }[],
  cmsId: string,
  breakpoint: string,
  property: string,
): { value: string | null; from: string | null } {
  const order = ['base', ...breakpoints.map((b) => b.name)]
  const upto = order.indexOf(breakpoint)
  for (let i = upto; i >= 0; i--) {
    const v = overrides[cmsId]?.[order[i]]?.[property]
    if (v !== undefined) return { value: v, from: order[i] }
  }
  return { value: null, from: null }
}

/** Sets a token by path (`['color', 'light', 'accent']`). */
export function setToken(state: DesignState, path: string[], value: string): DesignState {
  const next = clone(state)
  let node = next.tokens as Record<string, Json>
  for (const key of path.slice(0, -1)) {
    if (typeof node[key] !== 'object' || node[key] === null || Array.isArray(node[key])) node[key] = {}
    node = node[key] as Record<string, Json>
  }
  node[path[path.length - 1]] = value
  return next
}

/** Every leaf token: path, CSS variable name, value. */
export function tokenList(tokens: Record<string, Json>): { path: string[]; name: string; value: string }[] {
  const out: { path: string[]; name: string; value: string }[] = []
  const walk = (node: Json, path: string[]) => {
    if (node !== null && typeof node === 'object' && !Array.isArray(node)) {
      for (const [k, v] of Object.entries(node)) walk(v, [...path, k])
    } else if (typeof node === 'string' || typeof node === 'number') {
      // color.light.x and color.dark.x both become --color-x.
      const name = path[0] === 'color' ? ['color', ...path.slice(2)].join('-') : path.join('-')
      out.push({ path, name, value: String(node) })
    }
  }
  walk(tokens, [])
  return out
}

/** How many override targets and sections use a token ("affects N
 * sections"): overrides that reference it, and colour-token settings that
 * name it. `name` is the variable name (`space-4`, `color-accent`). */
export function tokenUses(state: DesignState, types: SectionTypeDef[], name: string): number {
  let n = 0
  const refers = (v: string) => v.startsWith('{') && v.endsWith('}') && v.slice(1, -1).replace(/\./g, '-') === name
  for (const bps of Object.values(state.overrides.overrides)) {
    if (Object.values(bps).some((p) => Object.values(p).some(refers))) n++
  }
  if (name.startsWith('color-')) {
    const color = name.slice('color-'.length)
    for (const tpl of Object.values(state.templates)) {
      for (const s of tpl.sections) {
        const def = types.find((t) => t.type === s.type)
        const keys = def?.settings.filter((d) => d.type === 'color-token') ?? []
        if (keys.some((d) => (s.settings?.[d.key] ?? d.default) === color)) n++
      }
    }
  }
  return n
}

// ---- undo/redo ----------------------------------------------------------------

/** A per-session history of draft states (E16a-07): at most `limit` undos. */
export class History<T> {
  private past: T[] = []
  private future: T[] = []
  constructor(private present: T, private readonly limit = 50) {}

  get current(): T {
    return this.present
  }
  get canUndo(): boolean {
    return this.past.length > 0
  }
  get canRedo(): boolean {
    return this.future.length > 0
  }

  /** Records a new state; redo is lost. */
  push(next: T): void {
    this.past.push(this.present)
    if (this.past.length > this.limit) this.past.shift()
    this.present = next
    this.future = []
  }

  undo(): T {
    const prev = this.past.pop()
    if (prev === undefined) return this.present
    this.future.push(this.present)
    this.present = prev
    return prev
  }

  redo(): T {
    const next = this.future.pop()
    if (next === undefined) return this.present
    this.past.push(this.present)
    this.present = next
    return next
  }

  /** Starts over from `state` (after a publish or discard). */
  reset(state: T): void {
    this.past = []
    this.future = []
    this.present = state
  }
}

// ---- contrast ---------------------------------------------------------------

/** `#rgb` or `#rrggbb` → [r, g, b] in 0..255, else null. */
export function parseHex(v: string): [number, number, number] | null {
  const m = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(v.trim())
  if (!m) return null
  const h = m[1].length === 3 ? [...m[1]].map((c) => c + c).join('') : m[1]
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)) as [number, number, number]
}

/** WCAG 2.x contrast ratio of two hex colours, or null if either isn't one. */
export function contrast(a: string, b: string): number | null {
  const ca = parseHex(a)
  const cb = parseHex(b)
  if (!ca || !cb) return null
  const lum = ([r, g, bl]: [number, number, number]) => {
    const f = (c: number) => {
      const s = c / 255
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
    }
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(bl)
  }
  const [hi, lo] = [lum(ca), lum(cb)].sort((x, y) => y - x)
  return (hi + 0.05) / (lo + 0.05)
}

/** Colour pairs below AA (4.5:1) in a scheme: text and muted on bg and
 * surface, plus accent on bg (links). */
export function contrastWarnings(tokens: Record<string, Json>): string[] {
  const out: string[] = []
  const color = tokens.color as Record<string, Record<string, string>> | undefined
  for (const scheme of ['light', 'dark']) {
    const c = color?.[scheme]
    if (!c) continue
    for (const [fg, bg] of [
      ['text', 'bg'],
      ['text', 'surface'],
      ['muted', 'bg'],
      ['accent', 'bg'],
    ]) {
      if (!(fg in c) || !(bg in c)) continue
      const r = contrast(c[fg], c[bg])
      if (r !== null && r < 4.5) out.push(`${scheme}: ${fg} on ${bg} is ${r.toFixed(2)}:1 (AA needs 4.5:1)`)
    }
  }
  return out
}
