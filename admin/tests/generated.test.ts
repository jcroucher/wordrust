// E03-06: the admin's built-in type list is the generated metadata, and the
// generated interfaces type-check against real record shapes (`npm run typecheck`).
import { describe, expect, it } from 'vitest'
import { TYPES, type CoreArticleFields, type FieldMeta, type TypeFields, type TypeId } from '../src/generated/types'
import { DEFAULT_TYPES } from '../src/store'
import type { FieldDef, TypeInfo } from '../src/api'

// Compile-time checks: the generated metadata is assignable to the admin's
// runtime types, and record values to the generated interfaces.
const asRuntime: TypeInfo[] = TYPES
const asField: FieldDef = TYPES[0].fields[0] satisfies FieldMeta
const article: CoreArticleFields = {
  title: 'Hello',
  slug: 'hello',
  body: { type: 'doc', content: [] },
  categories: [],
  tags: [],
  featured_image: null,
  sticky: false,
  noindex: false,
}
const ids: TypeId[] = ['core.article', 'core.page']
const pageTitle: TypeFields['core.page']['title'] = 'About'

describe('generated types', () => {
  it('backs the built-in type list', () => {
    expect(DEFAULT_TYPES).toBe(TYPES)
    expect(asRuntime.length).toBeGreaterThan(0)
    expect(asField.name).toBeTruthy()
    expect(article.title).toBe('Hello')
    expect(pageTitle).toBe('About')
  })

  it('covers the core content types and taxonomies in id order', () => {
    expect(TYPES.map((t) => t.id)).toEqual([...TYPES.map((t) => t.id)].sort())
    for (const id of ids) expect(TYPES.some((t) => t.id === id && t.kind === 'content')).toBe(true)
    expect(TYPES.find((t) => t.id === 'core.category')?.kind).toBe('taxonomy')
  })

  it('carries widgets and rules from the schemas', () => {
    const article = TYPES.find((t) => t.id === 'core.article')!
    const field = (name: string) => article.fields.find((f) => f.name === name)!
    expect(field('title')).toMatchObject({ widget: 'text', required: true, max: 300 })
    expect(field('excerpt').widget).toBe('textarea')
    expect(field('body').widget).toBe('richtext')
    expect(field('featured_image')).toMatchObject({ type: 'ref', to: 'core.media', widget: 'media' })
    expect(field('categories')).toMatchObject({ widget: 'terms', taxonomy: 'core.category' })
  })
})
