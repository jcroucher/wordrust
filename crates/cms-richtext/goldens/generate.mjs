// Generates HTML goldens for fixtures/richtext/*.json with @tiptap/html (server build).
import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { generateHTML } from '@tiptap/html/server'
import StarterKit from '@tiptap/starter-kit'
import Image from '@tiptap/extension-image'

const dir = new URL(`../tests/fixtures/${process.argv[2] ?? 'richtext'}/`, import.meta.url)
const extensions = [StarterKit, Image]
let n = 0
for (const f of readdirSync(dir).filter((f) => f.endsWith('.json')).sort()) {
  const doc = JSON.parse(readFileSync(new URL(f, dir), 'utf8'))
  let html
  try {
    html = generateHTML(doc, extensions)
  } catch (e) {
    html = `ERROR: ${e.message}`
  }
  writeFileSync(new URL(f.replace(/\.json$/, '.html'), dir), html)
  n++
}
console.log(`wrote ${n} goldens`)
