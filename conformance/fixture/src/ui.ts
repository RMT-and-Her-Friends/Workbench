import { createDraftSession, readDraftSnapshot } from '@rmt/workbench-ui'

interface Environment {
  lang: string
  texts: Record<string, string>
  theme: 'light' | 'dark'
  variables: Record<string, string>
  palette: string
  primary: string
  density: string
  visible: boolean
  width: number
  height: number
}

interface SurfaceBridge {
  view: string
  state: unknown
  dirty: boolean
  model: unknown
  environment: Environment
  events: EventTarget
  snapshot(data: unknown, dirty?: boolean): Promise<void>
  dispatch(data: unknown): Promise<unknown>
  command(id: string, data?: unknown): Promise<unknown>
}

declare global {
  interface Window {
    workbench: Promise<Readonly<SurfaceBridge>>
  }
}

interface Draft {
  value: string
}

interface Model {
  value: string
}

const api = await window.workbench
const input = document.getElementById('draft') as HTMLInputElement
const server = document.getElementById('server') as HTMLElement
const status = document.getElementById('status') as HTMLElement
const model = (api.model ?? {}) as Partial<Model>
const initial = typeof model.value === 'string' ? model.value : ''

const drafts = createDraftSession<Draft>(api, {
  create: () => ({ value: initial }),
  restore: state => readDraftSnapshot(state, value => {
    if (value !== null && typeof value === 'object' && typeof (value as Draft).value === 'string') {
      return { value: (value as Draft).value }
    }
    return undefined
  }),
  encode: draft => ({ value: draft.value }),
})

let serverValue = initial
input.value = drafts.draft.value
server.textContent = serverValue
status.textContent = ''

input.addEventListener('input', () => {
  void drafts.update({ value: input.value }).catch(error => {
    status.textContent = error instanceof Error ? error.message : 'draft error'
  })
})

api.events.addEventListener('update', (event: Event) => {
  const patch = (event as CustomEvent).detail
  if (
    patch !== null &&
    typeof patch === 'object' &&
    (patch as { kind?: unknown }).kind === 'state' &&
    typeof (patch as { value?: unknown }).value === 'string'
  ) {
    serverValue = (patch as { value: string }).value
    server.textContent = serverValue
  }
})
