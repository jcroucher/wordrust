// The visual editor's model (E16a-05 to E16a-07): edits on declared data,
// the draft's files, undo/redo over 50 operations, breakpoints, contrast.
import { describe, expect, it } from 'vitest'
import {
  History,
  addSection,
  contrast,
  contrastWarnings,
  effective,
  filesOf,
  moveSection,
  removeSection,
  resolve,
  setBlockSetting,
  setOverride,
  setSectionSetting,
  setToken,
  tokenList,
  tokenUses,
  type DesignState,
  type SectionTypeDef,
} from '../src/design/model'

const TYPES: SectionTypeDef[] = [
  { type: 'site-header', name: 'Header', region: 'header', pages: false, settings: [{ key: 'tagline', type: 'bool', label: 'Tagline', default: true }], blocks: { allowed: [], max: null } },
  { type: 'site-footer', name: 'Footer', region: 'footer', pages: false, settings: [{ key: 'background', type: 'color-token', label: 'Background', default: 'surface' }], blocks: { allowed: ['footer-link'], max: 8 } },
  { type: 'hero', name: 'Hero', region: 'main', pages: true, settings: [{ key: 'heading', type: 'text', label: 'Heading', default: 'Welcome' }], blocks: { allowed: [], max: null } },
  { type: 'post-list', name: 'Posts', region: 'main', pages: false, settings: [{ key: 'count', type: 'range', label: 'Count', default: 10, min: 1, max: 50 }], blocks: { allowed: [], max: null } },
]

function state(): DesignState {
  return {
    templates: {
      home: { sections: [{ id: 'header', type: 'site-header' }, { id: 'posts', type: 'post-list' }, { id: 'footer', type: 'site-footer', blocks: [{ id: 'a', type: 'footer-link', settings: { label: 'A' } }] }] },
      page: { sections: [{ id: 'header', type: 'site-header' }, { id: 'body', type: 'hero' }, { id: 'footer', type: 'site-footer' }] },
    },
    tokens: { color: { light: { bg: '#ffffff', text: '#1f2328', accent: '#0b5cad' } }, space: { '4': '1.5rem' }, breakpoint: { md: '768px', lg: '1280px' } },
    overrides: { format: 1, overrides: {} },
  }
}

const BPS = [{ name: 'md' }, { name: 'lg' }]

describe('selection', () => {
  it('resolves template sections, parts and blocks by data-cms-id', () => {
    const s = state()
    expect(resolve(s, TYPES, 'home', 'home/posts')).toEqual({ cmsId: 'home/posts', template: 'home', sectionId: 'posts' })
    expect(resolve(s, TYPES, 'home', 'part/header')).toMatchObject({ sectionId: 'header' })
    expect(resolve(s, TYPES, 'home', 'part/footer/a')).toMatchObject({ sectionId: 'footer', blockId: 'a' })
    expect(resolve(s, TYPES, 'home', 'page/body')).toBeNull()
  })
})

describe('edits', () => {
  it('a part setting changes in every template; a template section only in its own', () => {
    let s = setSectionSetting(state(), TYPES, 'home', 'header', 'tagline', false)
    expect(s.templates.home.sections[0].settings).toEqual({ tagline: false })
    expect(s.templates.page.sections[0].settings).toEqual({ tagline: false })
    s = setSectionSetting(s, TYPES, 'page', 'body', 'heading', 'Hi')
    expect(s.templates.page.sections[1].settings).toEqual({ heading: 'Hi' })
    expect(s.templates.home.sections[1].settings).toBeUndefined()
    // Back to the default.
    s = setSectionSetting(s, TYPES, 'page', 'body', 'heading', undefined)
    expect(s.templates.page.sections[1].settings).toBeUndefined()
    s = setBlockSetting(s, TYPES, 'home', 'footer', 'a', 'label', 'B')
    expect(s.templates.home.sections[2].blocks?.[0].settings).toEqual({ label: 'B' })
  })

  it('adds, moves and removes main sections; parts stay put', () => {
    const added = addSection(state(), TYPES, 'home', 'hero')
    expect(added.id).toBe('hero-1')
    let s = added.state
    expect(s.templates.home.sections.map((x) => x.id)).toEqual(['header', 'posts', 'hero-1', 'footer'])
    s = moveSection(s, TYPES, 'home', 'hero-1', -1)
    expect(s.templates.home.sections.map((x) => x.id)).toEqual(['header', 'hero-1', 'posts', 'footer'])
    // Can't move above the header or move the header.
    expect(moveSection(s, TYPES, 'home', 'hero-1', -1)).toBe(s)
    expect(moveSection(s, TYPES, 'home', 'header', 1)).toBe(s)
    expect(removeSection(s, TYPES, 'home', 'footer')).toBe(s)
    s = removeSection(s, TYPES, 'home', 'hero-1')
    expect(s.templates.home.sections.map((x) => x.id)).toEqual(['header', 'posts', 'footer'])
    expect(addSection(s, TYPES, 'home', 'hero').id).toBe('hero-1')
    expect(addSection(addSection(s, TYPES, 'home', 'hero').state, TYPES, 'home', 'hero').id).toBe('hero-2')
  })

  it('overrides set and clear per breakpoint, and inherit mobile-first', () => {
    let s = setOverride(state(), 'home/posts', 'md', 'text-align', 'center')
    s = setOverride(s, 'home/posts', 'base', 'padding-block', '{space.4}')
    const o = s.overrides.overrides
    expect(effective(o, BPS, 'home/posts', 'base', 'text-align')).toEqual({ value: null, from: null })
    expect(effective(o, BPS, 'home/posts', 'md', 'text-align')).toEqual({ value: 'center', from: 'md' })
    expect(effective(o, BPS, 'home/posts', 'lg', 'text-align')).toEqual({ value: 'center', from: 'md' })
    expect(effective(o, BPS, 'home/posts', 'lg', 'padding-block')).toEqual({ value: '{space.4}', from: 'base' })
    s = setOverride(s, 'home/posts', 'md', 'text-align', null)
    expect(s.overrides.overrides['home/posts']).toEqual({ base: { 'padding-block': '{space.4}' } })
    s = setOverride(s, 'home/posts', 'base', 'padding-block', '')
    expect(s.overrides.overrides).toEqual({})
  })

  it('tokens are listed by variable name and counted where used', () => {
    let s = setToken(state(), ['color', 'light', 'accent'], '#7a1fa2')
    expect(s.tokens).toMatchObject({ color: { light: { accent: '#7a1fa2' } } })
    expect(tokenList(s.tokens).map((t) => t.name)).toContain('color-accent')
    expect(tokenList(s.tokens).map((t) => t.name)).toContain('space-4')
    s = setOverride(s, 'home/posts', 'base', 'padding-block', '{space.4}')
    expect(tokenUses(s, TYPES, 'space-4')).toBe(1)
    // The footer's background defaults to `surface` in both templates.
    expect(tokenUses(s, TYPES, 'color-surface')).toBe(2)
  })
})

describe('the draft files', () => {
  it('lists only the files whose content changed, whatever the formatting', () => {
    const s = state()
    const live = {
      'templates/home.json': JSON.stringify(s.templates.home),
      'templates/page.json': JSON.stringify(s.templates.page, null, 4),
      'tokens.json': JSON.stringify(s.tokens),
    }
    expect(filesOf(s, live)).toEqual({})
    const next = setOverride(setSectionSetting(s, TYPES, 'page', 'body', 'heading', 'Hi'), 'page/body', 'base', 'gap', '1rem')
    const files = filesOf(next, live)
    expect(Object.keys(files).sort()).toEqual(['overrides.json', 'templates/page.json'])
    expect(JSON.parse(files['overrides.json'])).toEqual({ format: 1, overrides: { 'page/body': { base: { gap: '1rem' } } } })
    // Clearing the last override drops overrides.json from the draft again.
    expect(Object.keys(filesOf(setOverride(next, 'page/body', 'base', 'gap', null), live))).toEqual(['templates/page.json'])
  })
})

describe('undo/redo', () => {
  it('restores exact prior states across 50 operations', () => {
    const states: DesignState[] = [state()]
    const h = new History(states[0])
    for (let i = 1; i <= 50; i++) {
      const next = setOverride(h.current, 'home/posts', i % 2 ? 'base' : 'md', 'gap', `${i}px`)
      states.push(next)
      h.push(next)
    }
    for (let i = 49; i >= 0; i--) expect(h.undo()).toEqual(states[i])
    expect(h.canUndo).toBe(false)
    for (let i = 1; i <= 50; i++) expect(h.redo()).toEqual(states[i])
    expect(h.canRedo).toBe(false)
    // A new edit after undo drops the redo branch.
    h.undo()
    h.push(state())
    expect(h.canRedo).toBe(false)
  })

  it('keeps at most 50 undos', () => {
    const h = new History(0)
    for (let i = 1; i <= 60; i++) h.push(i)
    let n = 0
    while (h.canUndo) {
      h.undo()
      n++
    }
    expect(n).toBe(50)
    expect(h.current).toBe(10)
  })
})

describe('contrast', () => {
  it('computes WCAG ratios and warns below AA', () => {
    expect(contrast('#000', '#fff')).toBeCloseTo(21, 0)
    expect(contrast('#777777', '#ffffff')!).toBeLessThan(4.5)
    expect(contrast('red', '#fff')).toBeNull()
    expect(contrastWarnings(state().tokens)).toEqual([])
    const low = setToken(state(), ['color', 'light', 'text'], '#bbbbbb').tokens
    expect(contrastWarnings(low)).toEqual(['light: text on bg is 1.92:1 (AA needs 4.5:1)'])
  })
})
