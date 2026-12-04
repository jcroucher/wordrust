// A minimal MCP client over Streamable HTTP for the M4 DoD specs, speaking the
// wire directly so the specs see what a third-party client sees:
// - `Session` is the 2025-11-25 lifecycle: `initialize`, then requests on the
//   `Mcp-Session-Id`. Responses may stream (SSE); a server request that
//   arrives on the stream (`elicitation/create`) is answered with `answer`.
// - `stateless` is 2026-07-28: no session; every request carries the client
//   context in `_meta` and names itself in `Mcp-Method` / `Mcp-Name`.
// Tokens are minted with `cms token create` against the e2e database.
import { execFileSync } from 'node:child_process'

type Json = Record<string, any>

const root = new URL('../../..', import.meta.url).pathname

/** A PAT for the e2e admin, acting as `role`, with `scopes`. */
export function pat(scopes: string[], role = 'editor'): string {
  const env = {
    ...process.env,
    CMS_DATABASE_URL: process.env.E2E_DATABASE_URL!,
    CMS_DATA_DIR: process.env.E2E_DATA_DIR!,
    CMS_BASE_URL: process.env.CMS_URL!,
  }
  const out = execFileSync(
    process.env.E2E_CMS_BIN!,
    ['token', 'create', '--email', process.env.E2E_EMAIL!, '--scope', scopes.join(','), '--role', role, '--name', 'e2e', '--days', '1'],
    { env, cwd: root, encoding: 'utf8' },
  )
  const token = out.match(/wrpat_[0-9a-f]{64}/)?.[0]
  if (!token) throw new Error(`no token in: ${out}`)
  return token
}

const ELICITATION = { elicitation: {} }
const clientInfo = { name: 'wordrust-e2e', version: '0.0.0' }

/** Reads JSON-RPC messages from a JSON or SSE response, calling `onMessage` for each. */
async function readMessages(res: Response, onMessage: (m: Json) => Promise<boolean | void>): Promise<void> {
  const type = res.headers.get('content-type') ?? ''
  if (!type.includes('text/event-stream')) {
    const text = await res.text()
    if (text) await onMessage(JSON.parse(text))
    return
  }
  const reader = res.body!.getReader()
  const decoder = new TextDecoder()
  let buf = ''
  for (;;) {
    const { done, value } = await reader.read()
    if (done) return
    buf += decoder.decode(value, { stream: true })
    let at: number
    while ((at = buf.indexOf('\n\n')) >= 0) {
      const event = buf.slice(0, at)
      buf = buf.slice(at + 2)
      const data = event
        .split('\n')
        .filter((l) => l.startsWith('data:'))
        .map((l) => l.slice(5).trimStart())
        .join('\n')
      if (data && (await onMessage(JSON.parse(data)))) {
        await reader.cancel()
        return
      }
    }
  }
}

export class Session {
  private next = 1
  private constructor(
    private url: string,
    private token: string,
    private id: string,
    /** How the user answers an elicitation; `null`: the client can't elicit. */
    private answer: 'accept' | 'decline' | null,
  ) {}

  asked = 0

  static async open(baseURL: string, token: string, answer: 'accept' | 'decline' | null = 'accept'): Promise<Session> {
    const url = `${baseURL}/mcp`
    const res = await fetch(url, {
      method: 'POST',
      headers: { ...headers(token), 'Mcp-Method': 'initialize' },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: 0,
        method: 'initialize',
        params: { protocolVersion: '2025-11-25', capabilities: answer ? ELICITATION : {}, clientInfo },
      }),
    })
    if (!res.ok) throw new Error(`initialize: ${res.status} ${await res.text()}`)
    const id = res.headers.get('mcp-session-id')
    if (!id) throw new Error('no Mcp-Session-Id')
    let result: Json | undefined
    await readMessages(res, async (m) => {
      if (m.id === 0) result = m
      return m.id === 0
    })
    if (!result?.result) throw new Error(`initialize failed: ${JSON.stringify(result)}`)
    const s = new Session(url, token, id, answer)
    await s.post({ jsonrpc: '2.0', method: 'notifications/initialized' }, 'notifications/initialized')
    return s
  }

  private post(body: Json, method: string): Promise<Response> {
    return fetch(this.url, {
      method: 'POST',
      headers: { ...headers(this.token), 'Mcp-Session-Id': this.id, 'Mcp-Method': method },
      body: JSON.stringify(body),
    })
  }

  /** Sends a request and returns its response, answering elicitations on the way. */
  async request(method: string, params: Json = {}): Promise<Json> {
    const id = this.next++
    const res = await this.post({ jsonrpc: '2.0', id, method, params }, method)
    if (!res.ok) throw new Error(`${method}: ${res.status} ${await res.text()}`)
    let response: Json | undefined
    await readMessages(res, async (m) => {
      if (m.method === 'elicitation/create') {
        this.asked++
        const result = this.answer ? { action: this.answer, content: {} } : { action: 'cancel' }
        await this.post({ jsonrpc: '2.0', id: m.id, result }, 'elicitation/create')
        return false
      }
      if (m.id === id) {
        response = m
        return true
      }
      return false
    })
    if (!response) throw new Error(`${method}: no response`)
    return response
  }

  async tools(): Promise<string[]> {
    return (await this.request('tools/list')).result.tools.map((t: Json) => t.name)
  }

  /** A tool call's structured result (`{error}` for a tool error). */
  async call(name: string, args: Json): Promise<Json> {
    const r = await this.request('tools/call', { name, arguments: args })
    if (r.error) throw new Error(`${name}: ${JSON.stringify(r.error)}`)
    return r.result.structuredContent
  }

  async close(): Promise<void> {
    await fetch(this.url, { method: 'DELETE', headers: { ...headers(this.token), 'Mcp-Session-Id': this.id } })
  }
}

function headers(token: string): Record<string, string> {
  return {
    Authorization: `Bearer ${token}`,
    Accept: 'application/json, text/event-stream',
    'Content-Type': 'application/json',
  }
}

/** One 2026-07-28 request. `elicit` declares the elicitation capability. */
export async function stateless(
  baseURL: string,
  token: string,
  method: string,
  params: Json = {},
  opts: { elicit?: boolean } = {},
): Promise<{ status: number; body: Json }> {
  const _meta = {
    'io.modelcontextprotocol/protocolVersion': '2026-07-28',
    'io.modelcontextprotocol/clientInfo': clientInfo,
    'io.modelcontextprotocol/clientCapabilities': opts.elicit === false ? {} : ELICITATION,
  }
  const h: Record<string, string> = { ...headers(token), 'Mcp-Method': method, 'MCP-Protocol-Version': '2026-07-28' }
  if (method === 'tools/call') h['Mcp-Name'] = params.name
  const res = await fetch(`${baseURL}/mcp`, {
    method: 'POST',
    headers: h,
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params: { ...params, _meta } }),
  })
  let body: Json = {}
  if (res.ok) await readMessages(res, async (m) => ((body = m), m.id === 1))
  else body = { text: await res.text() }
  return { status: res.status, body }
}
