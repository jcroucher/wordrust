import { afterEach, describe, expect, it, vi } from 'vitest'
import { Editor, type JSONContent } from '@tiptap/core'
import { buildExtensions, toDoc } from '../src/editor/extensions'

let editor: Editor | null = null
afterEach(() => {
  editor?.destroy()
  editor = null
})

function roundTrip(doc: JSONContent): JSONContent {
  editor = new Editor({ extensions: buildExtensions(), content: doc })
  return editor.getJSON()
}

// JSON shapes from docs/slices/content-slice.md, "Rich text" node table.
const legacyHtml = {
  type: 'legacyHtml',
  attrs: { html: '<div class="wp-block-foo"><p>Hi</p></div>', source: 'block:acme/slider', note: 'Unsupported block' },
}
const embed = { type: 'embed', attrs: { url: 'https://www.youtube.com/watch?v=abc', provider: 'youtube' } }
const gallery = {
  type: 'gallery',
  attrs: {
    images: [
      { src: '/media/aa/one.jpg', alt: 'One', mediaId: 'm1' },
      { src: '/media/bb/two.jpg', alt: null, mediaId: null },
    ],
  },
}
const image = {
  type: 'image',
  attrs: { src: '/media/cc/pic.jpg', alt: 'A pic', title: 'Pic', width: 640, height: 480, mediaId: 'm3', caption: 'Caption here' },
}

describe('editor schema', () => {
  it.each([
    ['legacyHtml', legacyHtml],
    ['embed', embed],
    ['gallery', gallery],
    ['image', image],
  ])('round-trips the %s node unchanged', (_name, node) => {
    const doc = { type: 'doc', content: [node] }
    expect(roundTrip(doc)).toEqual(doc)
  })

  it('round-trips a mixed document with S4 nodes and marks', () => {
    const doc: JSONContent = {
      type: 'doc',
      content: [
        { type: 'heading', attrs: { level: 2 }, content: [{ type: 'text', text: 'Title' }] },
        {
          type: 'paragraph',
          content: [
            { type: 'text', text: 'Plain ' },
            { type: 'text', marks: [{ type: 'bold' }], text: 'bold' },
            { type: 'text', text: ' and ' },
            { type: 'text', marks: [{ type: 'link', attrs: { href: 'https://example.com', target: null, rel: null, class: null, title: null } }], text: 'a link' },
          ],
        },
        legacyHtml,
        { type: 'bulletList', content: [{ type: 'listItem', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'one' }] }] }] },
        { type: 'blockquote', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'quoted' }] }] },
        { type: 'codeBlock', attrs: { language: null }, content: [{ type: 'text', text: 'let x = 1;' }] },
        { type: 'horizontalRule' },
        image,
        embed,
        gallery,
      ],
    }
    expect(roundTrip(doc)).toEqual(doc)
  })

  it('fills defaults for missing attrs on custom nodes', () => {
    const out = roundTrip({ type: 'doc', content: [{ type: 'legacyHtml', attrs: { html: '<p>x</p>' } }, { type: 'gallery' }] })
    expect(out.content![0]).toEqual({ type: 'legacyHtml', attrs: { html: '<p>x</p>', source: null, note: null } })
    expect(out.content![1]).toEqual({ type: 'gallery', attrs: { images: [] } })
  })

  it('does not add target or rel to links (matches the S4 goldens)', () => {
    roundTrip({
      type: 'doc',
      content: [{ type: 'paragraph', content: [{ type: 'text', marks: [{ type: 'link', attrs: { href: 'https://example.com' } }], text: 'x' }] }],
    })
    const html = editor!.getHTML()
    expect(html).toContain('href="https://example.com"')
    expect(html).not.toContain('target=')
    expect(html).not.toContain('rel=')
  })

  it('does not render legacy HTML as live markup in serialised HTML', () => {
    roundTrip({ type: 'doc', content: [{ type: 'legacyHtml', attrs: { html: '<img src=x onerror=alert(1)>', source: null, note: null } }] })
    const html = editor!.getHTML()
    const parsed = new DOMParser().parseFromString(html, 'text/html')
    expect(parsed.querySelector('img')).toBeNull()
    expect(parsed.querySelector('div[data-type="legacy-html"]')?.getAttribute('data-html')).toBe('<img src=x onerror=alert(1)>')
  })

  it('round-trips legacyHtml through HTML (copy/paste)', () => {
    roundTrip({ type: 'doc', content: [legacyHtml] })
    const html = editor!.getHTML()
    editor!.destroy()
    editor = new Editor({ extensions: buildExtensions(), content: html })
    expect(editor.getJSON().content![0]).toEqual(legacyHtml)
  })

  it('toDoc accepts a doc object, a JSON string, or falls back to an empty doc', () => {
    const doc = { type: 'doc', content: [{ type: 'paragraph' }] }
    expect(toDoc(doc)).toBe(doc)
    expect(toDoc(JSON.stringify(doc))).toEqual(doc)
    expect(toDoc(null)).toEqual({ type: 'doc', content: [{ type: 'paragraph' }] })
    expect(toDoc('<p>html</p>')).toEqual({ type: 'doc', content: [{ type: 'paragraph' }] })
  })
})

describe('RichTextEditor toolbar', () => {
  it('applies a link from its URL field without submitting the surrounding form', async () => {
    const { mount, flushPromises } = await import('@vue/test-utils')
    const { defineComponent, h, ref } = await import('vue')
    const RichTextEditor = (await import('../src/editor/RichTextEditor.vue')).default
    const submitted = vi.fn()
    const doc = ref<JSONContent>({ type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'the guide' }] }] })
    const Host = defineComponent({
      setup: () => () =>
        h('form', { onSubmit: (e: Event) => (e.preventDefault(), submitted()) }, [
          h(RichTextEditor, { id: 'body', label: 'Body', modelValue: doc.value, 'onUpdate:modelValue': (d: JSONContent) => (doc.value = d) }),
        ]),
    })
    const w = mount(Host, { attachTo: document.body })
    await flushPromises()
    const ed = (w.findComponent(RichTextEditor).vm as unknown as { editor: Editor }).editor
    ed.commands.setTextSelection({ from: 5, to: 10 })
    await w.find('button[data-key="link"]').trigger('click')
    await flushPromises()
    // A group, not a nested form (its submit would save the whole item).
    expect(w.find('.editor-popover').element.tagName).toBe('DIV')
    expect(w.find('.editor-popover').attributes('role')).toBe('group')
    const input = w.find('#body-label-pop')
    await input.setValue('/guide')
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(submitted).not.toHaveBeenCalled()
    expect(w.find('.editor-popover').exists()).toBe(false)
    const para = doc.value.content![0]!.content!
    expect(para[1]).toMatchObject({ text: 'guide', marks: [{ type: 'link', attrs: { href: '/guide', target: null, rel: null } }] })
    // Toolbar buttons don't take focus from the text on mouse down.
    const md = new MouseEvent('mousedown', { bubbles: true, cancelable: true })
    w.find('button[data-key="bold"]').element.dispatchEvent(md)
    expect(md.defaultPrevented).toBe(true)
    w.unmount()
  })
})
