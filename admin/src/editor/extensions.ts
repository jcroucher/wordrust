// Tiptap extensions for the admin editor. The node names and attrs must match
// the slice node table in docs/slices/content-slice.md ("Rich text"), because
// cms-richtext renders the same JSON on the server.

import { Node, mergeAttributes, type AnyExtension, type JSONContent } from '@tiptap/core'
import StarterKit from '@tiptap/starter-kit'
import Image from '@tiptap/extension-image'
import { VueNodeViewRenderer } from '@tiptap/vue-3'
import type { Component } from 'vue'

export interface GalleryImage {
  src: string
  alt: string | null
  mediaId: string | null
}

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    legacyHtml: {
      insertLegacyHtml: (attrs: { html: string; source?: string | null; note?: string | null }) => ReturnType
    }
    embed: {
      insertEmbed: (attrs: { url: string; provider?: string | null }) => ReturnType
    }
    gallery: {
      insertGallery: (attrs: { images: GalleryImage[] }) => ReturnType
    }
    audio: {
      insertAudio: (attrs: { src: string }) => ReturnType
    }
    video: {
      insertVideo: (attrs: { src: string; width?: number | null; height?: number | null; poster?: string | null }) => ReturnType
    }
  }
}

/** Image with the slice attrs: src, alt, title, width, height, mediaId, caption. */
export const SliceImage = Image.extend({
  addAttributes() {
    return {
      ...this.parent?.(),
      mediaId: {
        default: null,
        parseHTML: (el) => el.getAttribute('data-media-id'),
        renderHTML: (attrs) => (attrs.mediaId ? { 'data-media-id': attrs.mediaId } : {}),
      },
      caption: {
        default: null,
        parseHTML: (el) => el.getAttribute('data-caption'),
        renderHTML: (attrs) => (attrs.caption ? { 'data-caption': attrs.caption } : {}),
      },
    }
  },
}).configure({ inline: false, allowBase64: false })

export const LegacyHtml = Node.create({
  name: 'legacyHtml',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,

  addAttributes() {
    return {
      html: { default: '', parseHTML: (el) => el.getAttribute('data-html') ?? el.innerHTML, renderHTML: () => ({}) },
      source: { default: null, parseHTML: (el) => el.getAttribute('data-source'), renderHTML: () => ({}) },
      note: { default: null, parseHTML: (el) => el.getAttribute('data-note'), renderHTML: () => ({}) },
    }
  },

  parseHTML() {
    return [{ tag: 'div[data-type="legacy-html"]' }]
  },

  // Clipboard/HTML serialisation only. The HTML stays an attribute and is never
  // injected as markup here; the server sanitises it when rendering pages.
  renderHTML({ node, HTMLAttributes }) {
    return [
      'div',
      mergeAttributes(HTMLAttributes, {
        'data-type': 'legacy-html',
        class: 'legacy-html',
        'data-html': node.attrs.html ?? '',
        'data-source': node.attrs.source ?? undefined,
        'data-note': node.attrs.note ?? undefined,
      }),
    ]
  },

  addCommands() {
    return {
      insertLegacyHtml:
        (attrs) =>
        ({ commands }) =>
          commands.insertContent({ type: this.name, attrs: { html: attrs.html, source: attrs.source ?? null, note: attrs.note ?? null } }),
    }
  },
})

export const Embed = Node.create({
  name: 'embed',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,

  addAttributes() {
    return {
      url: { default: '', parseHTML: (el) => el.getAttribute('data-url') ?? el.querySelector('a')?.getAttribute('href') ?? '', renderHTML: () => ({}) },
      provider: { default: null, parseHTML: (el) => el.getAttribute('data-provider'), renderHTML: () => ({}) },
    }
  },

  parseHTML() {
    return [{ tag: 'figure.embed' }]
  },

  renderHTML({ node, HTMLAttributes }) {
    const url = String(node.attrs.url ?? '')
    return [
      'figure',
      mergeAttributes(HTMLAttributes, { class: 'embed', 'data-url': url, 'data-provider': node.attrs.provider ?? undefined }),
      ['a', { href: url }, url],
    ]
  },

  addCommands() {
    return {
      insertEmbed:
        (attrs) =>
        ({ commands }) =>
          commands.insertContent({ type: this.name, attrs: { url: attrs.url, provider: attrs.provider ?? null } }),
    }
  },
})

export const Gallery = Node.create({
  name: 'gallery',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: true,

  addAttributes() {
    return {
      images: {
        default: [] as GalleryImage[],
        parseHTML: (el) =>
          Array.from(el.querySelectorAll('img')).map((img) => ({
            src: img.getAttribute('src') ?? '',
            alt: img.getAttribute('alt'),
            mediaId: img.getAttribute('data-media-id'),
          })),
        renderHTML: () => ({}),
      },
    }
  },

  parseHTML() {
    return [{ tag: 'figure.gallery' }]
  },

  renderHTML({ node, HTMLAttributes }) {
    const images = (node.attrs.images ?? []) as GalleryImage[]
    return [
      'figure',
      mergeAttributes(HTMLAttributes, { class: 'gallery' }),
      ...images.map((img) => ['img', { src: img.src, alt: img.alt ?? '', 'data-media-id': img.mediaId ?? undefined }]),
    ]
  },

  addCommands() {
    return {
      insertGallery:
        (attrs) =>
        ({ commands }) =>
          commands.insertContent({ type: this.name, attrs: { images: attrs.images } }),
    }
  },
})

export interface NodeViews {
  image?: Component
  legacyHtml?: Component
  embed?: Component
  gallery?: Component
  audio?: Component
  video?: Component
}

/**
 * Build the extension list. Node views are optional so tests (and any
 * headless use) get the same schema without mounting Vue components.
 */
/** Tiptap's `isAllowedUri`, as cms-richtext's `safe_href`: other schemes become ''. */
function safeUrl(url: string): string {
  const cleaned = url.replace(/[\s\u0000-\u001f\u007f]/g, '')
  const m = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(cleaned)
  const allowed = ['http', 'https', 'ftp', 'ftps', 'mailto', 'tel', 'callto', 'sms', 'cid', 'xmpp']
  return m && !allowed.includes(m[1]!.toLowerCase()) ? '' : url
}

/** `audio` / `video` (WordPress `[audio]`, `[video]`): native players. The HTML matches cms-richtext's. */
function mediaNode(tag: 'audio' | 'video') {
  return Node.create({
    name: tag,
    group: 'block',
    atom: true,
    selectable: true,
    draggable: true,

    addAttributes() {
      const media = (name: string) => ({ default: null, parseHTML: (el: HTMLElement) => el.querySelector(tag)?.getAttribute(name) ?? null, renderHTML: () => ({}) })
      return tag === 'audio'
        ? { src: { ...media('src'), default: '' } }
        : {
            src: { ...media('src'), default: '' },
            width: { default: null, parseHTML: (el: HTMLElement) => Number(el.querySelector('video')?.getAttribute('width')) || null, renderHTML: () => ({}) },
            height: { default: null, parseHTML: (el: HTMLElement) => Number(el.querySelector('video')?.getAttribute('height')) || null, renderHTML: () => ({}) },
            poster: media('poster'),
          }
    },

    parseHTML() {
      return [{ tag: `figure.${tag}` }]
    },

    renderHTML({ node, HTMLAttributes }) {
      const a = node.attrs as { src?: string; width?: number | null; height?: number | null; poster?: string | null }
      const player: Record<string, string> = { controls: '', preload: tag === 'video' ? 'metadata' : 'none', src: safeUrl(String(a.src ?? '')) }
      if (tag === 'video') {
        if (a.width && /^\d+$/.test(String(a.width))) player.width = String(a.width)
        if (a.height && /^\d+$/.test(String(a.height))) player.height = String(a.height)
        const poster = a.poster ? safeUrl(String(a.poster)) : ''
        if (poster) player.poster = poster
      }
      return ['figure', mergeAttributes(HTMLAttributes, { class: tag }), [tag, player]]
    },
  })
}

export const Audio = mediaNode('audio').extend({
  addCommands() {
    return {
      insertAudio:
        (attrs: { src: string }) =>
        ({ commands }) =>
          commands.insertContent({ type: 'audio', attrs }),
    }
  },
})

export const Video = mediaNode('video').extend({
  addCommands() {
    return {
      insertVideo:
        (attrs: { src: string; width?: number | null; height?: number | null; poster?: string | null }) =>
        ({ commands }) =>
          commands.insertContent({ type: 'video', attrs }),
    }
  },
})

export function buildExtensions(views: NodeViews = {}): AnyExtension[] {
  const withView = <T extends Node>(ext: T, view?: Component): AnyExtension =>
    view ? ext.extend({ addNodeView: () => VueNodeViewRenderer(view) }) : ext
  return [
    StarterKit.configure({
      heading: { levels: [1, 2, 3, 4, 5, 6] },
      link: {
        openOnClick: false,
        autolink: true,
        // Match cms-richtext's goldens: no target/rel injected on every link (S4).
        HTMLAttributes: { target: null, rel: null },
      },
    }),
    withView(SliceImage as unknown as Node, views.image),
    withView(LegacyHtml, views.legacyHtml),
    withView(Embed, views.embed),
    withView(Gallery, views.gallery),
    withView(Audio, views.audio),
    withView(Video, views.video),
  ]
}

export const EMPTY_DOC: JSONContent = { type: 'doc', content: [{ type: 'paragraph' }] }

/** Coerce an API value (JSON object or JSON string or null) into a Tiptap doc. */
export function toDoc(value: unknown): JSONContent {
  if (value && typeof value === 'object' && (value as JSONContent).type === 'doc') return value as JSONContent
  if (typeof value === 'string' && value.trim().startsWith('{')) {
    try {
      const parsed = JSON.parse(value)
      if (parsed?.type === 'doc') return parsed
    } catch {
      /* fall through */
    }
  }
  return EMPTY_DOC
}
