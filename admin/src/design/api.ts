// The visual editor's endpoints (M6). Every call goes through api.ts's `request`.
import { request } from '../api'
import type { EditorView } from './model'

export interface EditorDraft {
  theme: string
  base_release: string
  files: Record<string, string>
  revision: number
  updated_at: string
  /** The live release changed since the draft started. */
  stale: boolean
}

export interface EditorDoc {
  view: EditorView
  draft: EditorDraft | null
  /** The draft no longer loads over the live theme (shown so it can be discarded). */
  draft_problem: string | null
  release: string
}

export interface Published {
  release_id: string
  change_request_id: string
  commit_sha: string
  files: string[]
}

export const editorApi = {
  load(): Promise<EditorDoc> {
    return request('GET', '/editor')
  },
  /** Saves the draft (only the changed files); `revision` guards against another tab. */
  save(files: Record<string, string>, revision: number): Promise<{ draft: EditorDraft | null; view: EditorView }> {
    return request('PUT', '/editor/draft', { files, revision })
  },
  discard(): Promise<void> {
    return request('DELETE', '/editor/draft')
  },
  /** Publishes the draft as one theme release. Needs a fresh step-up. */
  publish(revision: number): Promise<Published> {
    return request('POST', '/editor/publish', { revision })
  },
}

/** The canvas URL for a template (the revision busts the browser's cache). */
export function previewUrl(template: string, revision: number): string {
  return `/_cms/editor/preview/${encodeURIComponent(template)}?r=${revision}`
}
