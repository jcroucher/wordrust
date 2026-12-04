// Render-capture (E16b-08, docs/migration/themes.md §3): loads pages in a
// headless browser at three widths and records what the theme generator and
// the design-from-URL safeguards need, as JSON:
//
//   node capture/capture.mjs --out capture.json [--width 375,768,1440] [--no-fingerprints]
//        [--public-site [--max-pages 20] [--delay-ms 1000]] URL...
//
// `--public-site` (design-from-URL, E16b-10, §5.1): only URLs on the first
// URL's origin, at most --max-pages, one page load per --delay-ms; robots.txt
// is honoured (for `*` and `wordrust-capture`); no cookies or credentials;
// a page that answers 401/403, shows a login form or a bot challenge is
// skipped and listed in `skipped` (the browser never submits anything).
//
// `--no-fingerprints` leaves out the safety hashes (render-capture of a
// theme the user owns doesn't need them; design-from-URL does).
//
// Per page and width: landmarks and their geometry, computed colours (with
// the area or text they cover), the fonts of body text and headings, the
// spacing values of block elements, button radii, a component inventory and
// the header/footer arrangement. Per page, once: the assets it loaded (URL,
// type, size, sha256) and, for the safety checks only, hashes of its text
// (8-word shingles) and of its CSS rule blocks. No screenshot and no text is
// written: only measurements and hashes.
//
// In the sandbox the browser has no egress but the oracle (render-capture)
// or the egress proxy (design-from-URL, which also checks robots.txt before
// calling this). Pages run with JavaScript enabled, as visitors see them.
import { chromium } from '@playwright/test'
import { createHash } from 'node:crypto'
import { writeFileSync } from 'node:fs'

const args = process.argv.slice(2)
let out = 'capture.json'
let widths = [375, 768, 1440]
let fingerprinting = true
// Design-from-URL (E16b-10): someone else's public site.
let publicSite = false
let maxPages = 20
let delayMs = 1000
const urls = []
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--out') out = args[++i]
  else if (args[i] === '--no-fingerprints') fingerprinting = false
  else if (args[i] === '--public-site') publicSite = true
  else if (args[i] === '--max-pages') maxPages = Number(args[++i])
  else if (args[i] === '--delay-ms') delayMs = Number(args[++i])
  else if (args[i] === '--width') widths = args[++i].split(',').map(Number)
  else urls.push(args[i])
}
if (!urls.length) {
  console.error('usage: capture.mjs --out capture.json URL...')
  process.exit(2)
}

const sha256 = (buf) => createHash('sha256').update(buf).digest('hex')

/** CSS rule blocks, normalised the way cms_themeconv::safety does: comments
 * removed, whitespace collapsed, lower-cased, split at `}`; blocks shorter
 * than 40 characters (too generic to mean copying) are left out. */
function cssBlocks(text) {
  return text
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .toLowerCase()
    .split('}')
    .map((b) => b.replace(/\s+/g, ' ').trim())
    .filter((b) => b.length >= 40)
    .map((b) => b + '}')
}

/** Runs in the page: measurements only. */
function measure() {
  const px = (v) => Math.round(parseFloat(v) || 0)
  const rect = (el) => {
    const r = el.getBoundingClientRect()
    return { x: Math.round(r.x), y: Math.round(r.y + scrollY), w: Math.round(r.width), h: Math.round(r.height) }
  }
  const visible = (el) => {
    const s = getComputedStyle(el)
    const r = el.getBoundingClientRect()
    return s.display !== 'none' && s.visibility !== 'hidden' && r.width > 0 && r.height > 0
  }
  const landmarks = []
  for (const [sel, kind] of [['header, [role=banner]', 'header'], ['nav, [role=navigation]', 'nav'], ['main, [role=main]', 'main'], ['aside, [role=complementary]', 'aside'], ['footer, [role=contentinfo]', 'footer']]) {
    for (const el of document.querySelectorAll(sel)) if (visible(el)) landmarks.push({ kind, rect: rect(el) })
  }
  // Colour usage: backgrounds by area, text by characters.
  const bg = {}
  const fg = {}
  const links = {}
  const all = [...document.querySelectorAll('body, body *')].filter(visible).slice(0, 4000)
  for (const el of all) {
    const s = getComputedStyle(el)
    const r = el.getBoundingClientRect()
    if (s.backgroundColor && s.backgroundColor !== 'rgba(0, 0, 0, 0)' && s.backgroundColor !== 'transparent') {
      bg[s.backgroundColor] = (bg[s.backgroundColor] || 0) + Math.round(r.width * r.height)
    }
    const own = [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent.trim()).join('')
    if (own) {
      const map = el.closest('a') ? links : fg
      map[s.color] = (map[s.color] || 0) + own.length
    }
  }
  const font = (el) => {
    if (!el) return null
    const s = getComputedStyle(el)
    return { family: s.fontFamily, size: px(s.fontSize), weight: Number(s.fontWeight) || 400, line_height: s.lineHeight === 'normal' ? 1.2 : Math.round((parseFloat(s.lineHeight) / parseFloat(s.fontSize)) * 100) / 100, transform: s.textTransform }
  }
  const p = [...document.querySelectorAll('main p, article p, p')].find(visible)
  const headings = {}
  for (const h of ['h1', 'h2', 'h3']) headings[h] = font([...document.querySelectorAll(h)].find(visible))
  const spacing = {}
  for (const el of all.filter((e) => ['P', 'SECTION', 'ARTICLE', 'DIV', 'HEADER', 'FOOTER', 'UL', 'H1', 'H2', 'H3', 'FIGURE'].includes(e.tagName)).slice(0, 1500)) {
    const s = getComputedStyle(el)
    for (const v of [s.marginTop, s.marginBottom, s.paddingTop, s.paddingBottom, s.paddingLeft, s.rowGap]) {
      const n = px(v)
      if (n > 0 && n < 400) spacing[n] = (spacing[n] || 0) + 1
    }
  }
  const radii = {}
  for (const el of document.querySelectorAll('button, .button, .wp-block-button__link, input[type=submit], a[class*=button]')) {
    if (!visible(el)) continue
    const n = px(getComputedStyle(el).borderTopLeftRadius)
    radii[n] = (radii[n] || 0) + 1
  }
  const main = document.querySelector('main') || document.body
  const content = [...main.querySelectorAll('p')].filter(visible).map((e) => e.getBoundingClientRect().width)
  content.sort((a, b) => b - a)
  // Components: structures, not content.
  const components = []
  const has = (sel) => [...document.querySelectorAll(sel)].some(visible)
  if (has('form[role=search], form.search-form, input[type=search]')) components.push('search-form')
  if (has('.pagination, .nav-links, nav[aria-label*=agination i], .wp-block-query-pagination')) components.push('pagination')
  if (has('#comments, .comments-area, .wp-block-comments')) components.push('comments')
  if (has('aside, .widget-area, .sidebar')) components.push('sidebar')
  const articles = [...main.querySelectorAll('article')].filter(visible)
  if (articles.length >= 2) {
    const tops = new Set(articles.slice(0, 6).map((a) => Math.round(a.getBoundingClientRect().top)))
    components.push(tops.size < Math.min(articles.length, 6) ? 'card-grid' : 'post-list')
    if (articles.some((a) => a.querySelector('img'))) components.push('post-images')
  }
  const firstH = [...main.querySelectorAll('h1, h2')].find(visible)
  if (firstH && firstH.getBoundingClientRect().top + scrollY < innerHeight * 0.6 && px(getComputedStyle(firstH).fontSize) >= 40) components.push('hero')
  if (has('.wp-block-buttons, .wp-block-button')) components.push('buttons')
  if (has('blockquote')) components.push('quote')
  // Header and footer arrangement.
  const header = document.querySelector('header, [role=banner]')
  let header_layout = 'none'
  if (header && visible(header)) {
    const title = header.querySelector('.site-title, .site-branding, [rel=home], h1, a')
    const nav = header.querySelector('nav')
    if (title && nav && visible(nav)) {
      const t = title.getBoundingClientRect()
      const n = nav.getBoundingClientRect()
      header_layout = n.top > t.bottom - 4 ? 'stacked' : n.left > t.left ? 'title-left-nav-right' : 'nav-left-title-right'
    } else header_layout = 'title-only'
  }
  const footer = [...document.querySelectorAll('footer, [role=contentinfo]')].filter(visible).pop()
  let footer_columns = 0
  if (footer) {
    const kids = [...footer.querySelectorAll(':scope > *, :scope > * > *')].filter(visible)
    const tops = {}
    for (const k of kids) tops[Math.round(k.getBoundingClientRect().top / 8)] = (tops[Math.round(k.getBoundingClientRect().top / 8)] || 0) + 1
    footer_columns = Math.max(1, ...Object.values(tops))
  }
  return {
    viewport: innerWidth,
    landmarks,
    colors: { background: bg, text: fg, links },
    root_background: getComputedStyle(document.body).backgroundColor,
    fonts: { body: font(p || document.body), ...headings },
    spacing,
    radii,
    content_width: Math.round(content[0] || main.getBoundingClientRect().width),
    page_width: Math.round(document.documentElement.scrollWidth),
    components,
    header_layout,
    footer_columns,
    images: [...document.images].filter(visible).length,
  }
}

/** Runs in the page: hashes of its text and CSS, for the safeguards. */
function fingerprints() {
  const words = (document.body.innerText || '').toLowerCase().replace(/[^\p{L}\p{N}\s]/gu, ' ').split(/\s+/).filter(Boolean)
  const shingles = []
  for (let i = 0; i + 8 <= words.length && shingles.length < 5000; i++) shingles.push(words.slice(i, i + 8).join(' '))
  // Raw CSS text of <style> elements; linked sheets are read by the caller.
  const inline = [...document.querySelectorAll('style')].map((e) => e.textContent || '')
  return { shingles, inline, title: document.title, site_name: document.querySelector('meta[property="og:site_name"]')?.content || '' }
}

/** robots.txt rules for us: Disallow prefixes under `*` or our agent. */
async function robots(origin) {
  try {
    const res = await fetch(`${origin}/robots.txt`, { redirect: 'follow', headers: { 'user-agent': 'wordrust-capture/1' } })
    if (!res.ok) return []
    const lines = (await res.text()).split(/\r?\n/)
    const out = []
    let applies = false
    for (const raw of lines) {
      const line = raw.replace(/#.*/, '').trim()
      const [k, ...rest] = line.split(':')
      const v = rest.join(':').trim()
      if (/^user-agent$/i.test(k)) applies = v === '*' || /wordrust-capture/i.test(v)
      else if (applies && /^disallow$/i.test(k) && v) out.push(v)
    }
    return out
  } catch {
    return []
  }
}

const skipped = []
let targets = urls
if (publicSite) {
  const origin = new URL(urls[0]).origin
  const disallow = await robots(origin)
  targets = []
  for (const u of urls) {
    const url = new URL(u)
    if (url.origin !== origin) skipped.push({ url: u, reason: 'another site (one site at a time)' })
    else if (url.username || url.password) skipped.push({ url: u, reason: 'credentials in the URL' })
    else if (disallow.some((d) => url.pathname.startsWith(d))) skipped.push({ url: u, reason: 'disallowed by robots.txt' })
    else if (targets.length >= maxPages) skipped.push({ url: u, reason: `more than ${maxPages} pages` })
    else targets.push(u)
  }
}

/** Runs in the page: why a public page shouldn't be used, if it shouldn't. */
function refusal() {
  if (document.querySelector('input[type=password]')) return 'a login form'
  const t = (document.title + ' ' + (document.body.innerText || '').slice(0, 2000)).toLowerCase()
  if (/just a moment|attention required|verify you are (a )?human|are you a robot|captcha/.test(t) || document.querySelector('iframe[src*=captcha], iframe[src*=challenge]')) return 'a bot challenge'
  if (/subscribe to (continue|read)|this content is for (members|subscribers)/.test(t)) return 'a paywall'
  return null
}

const browser = await chromium.launch()
const result = { format: 1, captured_at: new Date().toISOString(), pages: [], skipped }
let first = true
for (const url of targets) {
  if (publicSite && !first) await new Promise((r) => setTimeout(r, delayMs))
  first = false
  const page = { url, widths: [], assets: [], safety: {} }
  for (const width of widths) {
    const ctx = await browser.newContext({ viewport: { width, height: 900 }, deviceScaleFactor: 1, userAgent: 'wordrust-capture/1 (+render-capture)' })
    const tab = await ctx.newPage()
    const assets = []
    const cssBodies = []
    if (width === widths[0]) {
      tab.on('response', async (res) => {
        try {
          const type = res.request().resourceType()
          if (!['image', 'stylesheet', 'font', 'script'].includes(type)) return
          const body = await res.body()
          assets.push({ url: res.url(), type, bytes: body.length, sha256: sha256(body) })
          if (type === 'stylesheet') cssBodies.push(body.toString('utf8'))
        } catch {
          // Bodies of redirects and aborted requests aren't available.
        }
      })
    }
    const res = await tab.goto(url, { waitUntil: 'networkidle', timeout: 30_000 })
    if (publicSite) {
      const status = res ? res.status() : 0
      const why = status === 401 || status === 403 ? `HTTP ${status}` : await tab.evaluate(refusal)
      if (why) {
        skipped.push({ url, reason: why })
        await ctx.close()
        page.widths = []
        break
      }
    }
    const m = await tab.evaluate(measure)
    m.status = res ? res.status() : 0
    page.widths.push(m)
    if (width === widths[0] && fingerprinting) {
      const f = await tab.evaluate(fingerprints)
      const sheets = [...f.inline, ...cssBodies]
      page.safety = {
        title: f.title,
        site_name: f.site_name,
        host: new URL(url).hostname,
        text: [...new Set(f.shingles.map(sha256))],
        css_blocks: [...new Set(sheets.flatMap(cssBlocks).map(sha256))],
      }
    }
    if (width === widths[0]) page.assets = assets
    await ctx.close()
  }
  if (page.widths.length) result.pages.push(page)
}
await browser.close()
writeFileSync(out, JSON.stringify(result, null, 1) + '\n')
console.log(`captured ${urls.length} page(s) at ${widths.join(', ')} px → ${out}`)
