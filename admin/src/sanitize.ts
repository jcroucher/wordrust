import DOMPurify from 'dompurify'

/**
 * Sanitise imported/legacy HTML for an in-admin preview. The server sanitises
 * again (ammonia) when rendering public pages; this is only for display here.
 */
export function sanitizePreview(html: string): string {
  return DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['style', 'form', 'input', 'button', 'textarea', 'select', 'iframe', 'object', 'embed', 'script'],
    FORBID_ATTR: ['style', 'srcset'],
  })
}
