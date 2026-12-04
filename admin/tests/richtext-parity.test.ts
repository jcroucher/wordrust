// E04-03: what the editor shows is what the site renders. Every document of
// the cms-richtext golden corpus (34 hand-written + 300 seeded random + slice nodes) is
// loaded into the admin editor with its real extensions; the JSON it would
// save and the HTML it shows go to
// crates/cms-richtext/tests/fixtures/editor/corpus.json, and the Rust test
// `editor_parity` renders that JSON on the server and requires the same HTML.
// Regenerate after changing the editor's extensions with
// `UPDATE_EDITOR_CORPUS=1 npx vitest run tests/richtext-parity.test.ts`.
import { describe, expect, it } from 'vitest'
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { Editor, type JSONContent } from '@tiptap/core'
import { buildExtensions } from '../src/editor/extensions'

const fixtures = resolve(__dirname, '../../crates/cms-richtext/tests/fixtures')
const out = join(fixtures, 'editor', 'corpus.json')

interface Entry {
  name: string
  doc: JSONContent
  html: string
}

function corpus(): Entry[] {
  const entries: Entry[] = []
  for (const dir of ['richtext', 'richtext-random', 'richtext-slice']) {
    for (const f of readdirSync(join(fixtures, dir)).filter((f) => f.endsWith('.json')).sort()) {
      const input = JSON.parse(readFileSync(join(fixtures, dir, f), 'utf8')) as JSONContent
      const editor = new Editor({ extensions: buildExtensions(), content: input })
      entries.push({ name: `${dir}/${f.replace(/\.json$/, '')}`, doc: editor.getJSON(), html: editor.getHTML() })
      editor.destroy()
    }
  }
  return entries
}

// Builds a real editor per document: slow when the machine is busy.
describe('editor ↔ server rendering parity', { timeout: 30_000 }, () => {
  it('the editor corpus is current (the Rust side checks the server render)', () => {
    const entries = corpus()
    expect(entries.length).toBe(335)
    if (process.env.UPDATE_EDITOR_CORPUS) {
      mkdirSync(join(fixtures, 'editor'), { recursive: true })
      writeFileSync(out, `[\n${entries.map((e) => JSON.stringify(e)).join(',\n')}\n]\n`)
    }
    const committed = JSON.parse(readFileSync(out, 'utf8')) as Entry[]
    expect(committed).toEqual(entries)
  })

  it('saving round-trips the JSON unchanged (edit → save → reload)', () => {
    for (const e of corpus()) {
      const editor = new Editor({ extensions: buildExtensions(), content: e.doc })
      expect(editor.getJSON(), e.name).toEqual(e.doc)
      editor.destroy()
    }
  })
})
