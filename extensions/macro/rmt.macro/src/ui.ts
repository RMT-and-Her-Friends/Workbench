import { createDraftSession, readDraftSnapshot, type DraftSession, type WorkbenchUiApi } from '@rmt/workbench-ui'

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

interface SurfaceBridge extends WorkbenchUiApi {
  environment: Environment
}

declare global {
  interface Window {
    workbench: Promise<Readonly<SurfaceBridge>>
  }
}

type TitleMap = Record<string, string>
type Child = Node | string | null | undefined | false
type Props = Record<string, unknown>

interface ActionView {
  id: string
  title: TitleMap
}

interface MacroStep {
  actionId: string
  config?: Record<string, unknown>
}

interface MacroContent {
  name: string
  description: string
  steps: MacroStep[]
}

interface SavedMacro extends MacroContent {
  id: string
  revision: number
}

interface EditorDraft extends MacroContent {
  id: string | null
  revision: number | null
}

interface Model {
  macros: SavedMacro[]
  actions: ActionView[]
  invalid: string[]
  canPersist: boolean
}

interface RunResult {
  ok: boolean
  output?: string
  code?: string
  actionId?: string
  step?: number
  detail?: string
  steps?: number
  completed?: number
}

type RunState = 'idle' | 'starting' | 'running' | 'cancelling' | 'completed' | 'failed' | 'cancelled' | 'unknown'

interface RunView {
  state: RunState
  runId?: string
  stepIndex?: number
  total?: number
  actionId?: string | null
  completed?: number
  result?: RunResult
  errorText?: string
  startedAt?: number
}

interface Notice {
  kind: 'info' | 'error' | 'success'
  text: string
}

type Conflict =
  | { kind: 'modified'; remote: SavedMacro }
  | { kind: 'deleted' }

interface DialogButton {
  value: string
  label: string
  kind?: 'primary' | 'danger' | 'quiet'
}

const MAX_STEPS_UI = 32
const MAX_OWN_OPS = 24
const api = await window.workbench
const app = document.getElementById('app') as HTMLElement

let env: Environment = api.environment
let macros: SavedMacro[] = []
let actions: ActionView[] = []
let canPersist = true
let selectedId: string | null = null
let drafts: DraftSession<EditorDraft>
let conflict: Conflict | undefined
let notice: Notice | undefined
let addActionId = ''
let runInput = ''
let runView: RunView = { state: 'idle' }
let saving = false
let deleting = false
let refreshing = false
let reconciling = false
const history: { past: EditorDraft[]; future: EditorDraft[]; lastKey?: string; lastAt: number } = {
  past: [], future: [], lastAt: 0,
}
const lastOwnOps = new Set<string>()
const pendingStatePatches: Record<string, unknown>[] = []
let stateQueue: Promise<void> = Promise.resolve()

let noticeHost: HTMLElement | undefined
let sidebarHost: HTMLElement | undefined
let editorHost: HTMLElement | undefined
let runnerHost: HTMLElement | undefined
let conflictHost: HTMLElement | undefined
let refreshButton: HTMLButtonElement | undefined

function t(key: string, fallback = key): string {
  return env.texts[key] ?? fallback
}

function tf(key: string, values: Record<string, string | number>): string {
  let text = t(key)
  for (const [name, value] of Object.entries(values)) text = text.replaceAll(`{${name}}`, String(value))
  return text
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function isRevision(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 1
}

function normalizeStep(raw: unknown): MacroStep | null {
  if (!isRecord(raw) || typeof raw.actionId !== 'string' || !raw.actionId) return null
  const step: MacroStep = { actionId: raw.actionId }
  if (isRecord(raw.config)) step.config = clone(raw.config)
  return step
}

function normalizeSteps(raw: unknown): MacroStep[] | null {
  if (!Array.isArray(raw)) return null
  const steps: MacroStep[] = []
  for (const item of raw) {
    const step = normalizeStep(item)
    if (!step) return null
    steps.push(step)
  }
  return steps
}

function normalizeAction(value: unknown): ActionView | null {
  if (!isRecord(value) || typeof value.id !== 'string' || !value.id) return null
  const title: TitleMap = {}
  if (isRecord(value.title)) {
    for (const [lang, text] of Object.entries(value.title)) if (typeof text === 'string') title[lang] = text
  }
  return { id: value.id, title }
}

function normalizeSavedMacro(value: unknown): SavedMacro | null {
  if (!isRecord(value) || typeof value.id !== 'string' || !value.id || !isRevision(value.revision)) return null
  if (typeof value.name !== 'string') return null
  const steps = normalizeSteps(value.steps)
  if (!steps) return null
  return {
    id: value.id,
    revision: value.revision,
    name: value.name,
    description: typeof value.description === 'string' ? value.description : '',
    steps,
  }
}

function normalizeMacros(raw: unknown): SavedMacro[] {
  if (!Array.isArray(raw)) return []
  const result: SavedMacro[] = []
  for (const value of raw) {
    const macro = normalizeSavedMacro(value)
    if (macro) result.push(macro)
  }
  return result
}

function normalizeDraft(raw: unknown): EditorDraft | undefined {
  if (!isRecord(raw)) return undefined
  if (typeof raw.name !== 'string' || typeof raw.description !== 'string') return undefined
  const steps = normalizeSteps(raw.steps)
  if (!steps) return undefined
  let id: string | null = null
  let revision: number | null = null
  if (raw.id !== null && raw.id !== undefined) {
    if (typeof raw.id !== 'string' || !raw.id || !isRevision(raw.revision)) return undefined
    id = raw.id
    revision = raw.revision
  }
  return { id, revision, name: raw.name, description: raw.description, steps }
}

function normalizeModel(raw: unknown): Model {
  const record = isRecord(raw) ? raw : {}
  const normalizedActions: ActionView[] = []
  if (Array.isArray(record.actions)) {
    for (const value of record.actions) {
      const action = normalizeAction(value)
      if (action) normalizedActions.push(action)
    }
  }
  return {
    macros: normalizeMacros(record.macros),
    actions: normalizedActions,
    invalid: Array.isArray(record.invalid) ? record.invalid.filter((item): item is string => typeof item === 'string') : [],
    canPersist: record.canPersist !== false,
  }
}

function emptyDraft(): EditorDraft {
  return { id: null, revision: null, name: '', description: '', steps: [] }
}

function savedContent(macro: SavedMacro): MacroContent {
  return { name: macro.name, description: macro.description, steps: clone(macro.steps) }
}

function draftFromMacro(macro: SavedMacro): EditorDraft {
  return { id: macro.id, revision: macro.revision, ...savedContent(macro) }
}

function sameContent(a: MacroContent, b: MacroContent): boolean {
  return JSON.stringify({ name: a.name, description: a.description, steps: a.steps }) ===
    JSON.stringify({ name: b.name, description: b.description, steps: b.steps })
}

function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag)
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue
    if (key === 'class') node.className = String(value)
    else if (key === 'text') node.textContent = String(value)
    else if (key === 'value') (node as unknown as { value: string }).value = String(value)
    else if (key === 'disabled' || key === 'selected' || key === 'checked') (node as unknown as Record<string, unknown>)[key] = Boolean(value)
    else if (key.startsWith('on') && typeof value === 'function') node.addEventListener(key.slice(2), value as EventListener)
    else if (value === true) node.setAttribute(key, '')
    else node.setAttribute(key, String(value))
  }
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue
    node.append(child)
  }
  return node
}

function titleOf(map: TitleMap): string {
  return map[env.lang] ?? map.en ?? Object.values(map)[0] ?? ''
}

function actionTitle(id: string): string {
  const action = actions.find(item => item.id === id)
  return action ? (titleOf(action.title) || id) : `${t('editor.actionUnavailable')} · ${id}`
}

function actionAvailable(id: string): boolean {
  return actions.some(action => action.id === id)
}

function errorCode(error: unknown): string {
  if (isRecord(error) && typeof error.message === 'string' && error.message) return error.message
  if (error instanceof Error && error.message) return error.message
  return 'unknown'
}

function errorMessage(code: string, detail?: string, actionId?: string): string {
  const base = t(`error.${code}`, t('error.unknown'))
  if ((code === 'actionUnavailable' || code === 'actionFailed') && actionId) {
    const suffix = code === 'actionFailed' && detail ? ` (${detail})` : ''
    return `${base} ${actionTitle(actionId)}${suffix}`
  }
  return detail ? `${base} (${detail})` : base
}

function normalizeRunResult(raw: unknown): RunResult {
  if (!isRecord(raw)) return { ok: false, code: 'invalid' }
  return {
    ok: raw.ok === true,
    ...(typeof raw.output === 'string' ? { output: raw.output } : {}),
    ...(typeof raw.code === 'string' ? { code: raw.code } : {}),
    ...(typeof raw.actionId === 'string' ? { actionId: raw.actionId } : {}),
    ...(typeof raw.step === 'number' ? { step: raw.step } : {}),
    ...(typeof raw.detail === 'string' ? { detail: raw.detail } : {}),
    ...(typeof raw.steps === 'number' ? { steps: raw.steps } : {}),
    ...(typeof raw.completed === 'number' ? { completed: raw.completed } : {}),
  }
}

function validateDraft(draft: EditorDraft, forRun = false): string | undefined {
  if (!draft.name.trim()) return t('editor.validationName')
  if (draft.name.trim().length > 80) return t('editor.validationName')
  if (draft.steps.some(step => !step.actionId)) return t('editor.validationSteps')
  if (draft.steps.length > MAX_STEPS_UI) return t('editor.validationSteps')
  if (forRun && !draft.steps.length) return t('run.needStep')
  return undefined
}

function isRunActive(state: RunState = runView.state): boolean {
  return state === 'starting' || state === 'running' || state === 'cancelling'
}

function showNotice(kind: Notice['kind'], text: string): void {
  notice = { kind, text }
  paintNotice()
}

function clearHistory(): void {
  history.past = []
  history.future = []
  history.lastKey = undefined
  history.lastAt = 0
}

function paintNotice(): void {
  if (!noticeHost) return
  if (!notice) {
    noticeHost.replaceChildren()
    return
  }
  noticeHost.replaceChildren(h('div', {
    class: `notice ${notice.kind === 'info' ? '' : notice.kind}`,
    role: notice.kind === 'error' ? 'alert' : 'status',
    'data-role': 'notice',
  }, h('span', { text: notice.text })))
}

/* ------------------------------ dialogs ------------------------------ */

function chooseDialog(title: string, message: string, buttons: DialogButton[]): Promise<string | null> {
  return new Promise(resolve => {
    const dialog = document.createElement('dialog')
    dialog.className = 'modal'
    let settled = false
    const finish = (value: string | null) => {
      if (settled) return
      settled = true
      resolve(value)
      if (dialog.open) dialog.close()
      dialog.remove()
    }
    dialog.addEventListener('cancel', event => {
      event.preventDefault()
      finish(null)
    })
    dialog.addEventListener('click', event => {
      if (event.target === dialog) finish(null)
    })
    const controls = buttons.map(item => h('button', {
      class: `btn${item.kind === 'primary' ? ' primary' : item.kind === 'danger' ? ' danger' : item.kind === 'quiet' ? ' quiet' : ''}`,
      type: 'button',
      'data-dialog-action': item.value,
      onclick: () => finish(item.value),
    }, item.label))
    dialog.append(h('div', { class: 'modal-card', role: 'document' },
      h('h3', { class: 'modal-title', text: title }),
      h('p', { class: 'modal-body', text: message }),
      h('div', { class: 'modal-actions' }, ...controls),
    ))
    document.body.append(dialog)
    dialog.showModal()
  })
}

function dialogOpen(): boolean {
  return !!document.querySelector('dialog[open]')
}

/* --------------------------- draft lifecycle -------------------------- */

function pushHistory(previous: EditorDraft, key?: string): void {
  const now = Date.now()
  const coalesce = key !== undefined && history.lastKey === key && now - history.lastAt < 800 && history.past.length > 0
  if (!coalesce) {
    history.past.push(clone(previous))
    if (history.past.length > 100) history.past.shift()
  }
  history.future = []
  history.lastKey = key
  history.lastAt = now
}

function editDraft(change: (next: EditorDraft) => void, key?: string): void {
  if (saving || deleting) return
  const previous = clone(drafts.draft)
  const next = clone(previous)
  change(next)
  if (JSON.stringify(previous) === JSON.stringify(next)) return
  pushHistory(previous, key)
  if (notice) {
    notice = undefined
    paintNotice()
  }
  void drafts.update(next).catch(error => showNotice('error', errorMessage(errorCode(error))))
  paintSidebar()
  paintEditorChrome()
  void adoptIfClean()
}

async function undo(): Promise<void> {
  if (saving || deleting || !history.past.length) return
  const previous = history.past.pop() as EditorDraft
  history.future.push(clone(drafts.draft))
  history.lastKey = undefined
  history.lastAt = 0
  notice = undefined
  void drafts.update(previous).catch(error => showNotice('error', errorMessage(errorCode(error))))
  paintSidebar()
  paintEditor()
  paintNotice()
  await adoptIfClean()
}

async function redo(): Promise<void> {
  if (saving || deleting || !history.future.length) return
  const next = history.future.pop() as EditorDraft
  history.past.push(clone(drafts.draft))
  history.lastKey = undefined
  history.lastAt = 0
  notice = undefined
  void drafts.update(next).catch(error => showNotice('error', errorMessage(errorCode(error))))
  paintSidebar()
  paintEditor()
  paintNotice()
  await adoptIfClean()
}

/* ----------------------------- rendering ----------------------------- */

function paintShell(): void {
  noticeHost = h('div', { class: 'notice-host' })
  sidebarHost = h('div', { class: 'sidebar-host' })
  editorHost = h('div', { class: 'editor-host' })
  runnerHost = h('div', { class: 'runner-host' })
  refreshButton = h('button', {
    class: 'btn refresh-btn', type: 'button', 'data-role': 'refresh', disabled: refreshing,
    onclick: () => { void refresh() },
  }, refreshing ? '…' : `↻ ${t('refresh')}`)
  const header = h('header', { class: 'topbar' },
    h('div', { class: 'topbar-title' },
      h('h1', { text: t('title') }),
      h('p', { text: t('app.subtitle') }),
    ),
    refreshButton,
  )
  const children: Node[] = [header]
  if (!canPersist) {
    children.push(h('div', { class: 'banner', role: 'status', 'data-role': 'storage-banner' }, h('span', { text: t('storage.unavailable') })))
  }
  children.push(h('div', { class: 'layout' },
    sidebarHost,
    h('main', { class: 'main' },
      noticeHost,
      h('div', { class: 'editor-wrap' },
        h('div', { class: 'editor-grid' }, editorHost, runnerHost),
      ),
    ),
  ))
  app.replaceChildren(...children)
}

function paintSidebar(): void {
  if (!sidebarHost) return
  const draft = drafts.draft
  const dirty = drafts.dirty
  const items: HTMLElement[] = []
  const draftOrphan = draft.id === null || !macros.some(macro => macro.id === draft.id)
  if (draft.id === null || (draftOrphan && selectedId === draft.id && (dirty || conflict))) {
    items.push(h('div', { class: 'macro-item selected draft-item', 'data-role': 'draft-item' },
      h('span', { class: 'glyph', text: draft.name.trim().slice(0, 1).toLocaleUpperCase() || '+' }),
      h('span', { class: 'meta' },
        h('span', { class: 'name' }, draft.name.trim() || t('draft.new'),
          dirty ? h('span', { class: 'dirty-indicator', title: t('editor.unsavedHint') }) : null),
        h('span', { class: 'sub', text: `${draft.steps.length} ${t('list.steps')}${dirty ? ` · ${t('unsaved')}` : ''}` }),
      ),
    ))
  }
  for (const macro of macros) {
    const active = macro.id === selectedId
    const displayName = active ? (draft.name.trim() || macro.name) : macro.name
    const count = active ? draft.steps.length : macro.steps.length
    items.push(h('button', {
      class: `macro-item${active ? ' selected' : ''}`,
      type: 'button',
      'data-macro-id': macro.id,
      title: macro.name,
      onclick: () => { void requestSelect(macro.id) },
    },
    h('span', { class: 'glyph', text: macro.name.trim().slice(0, 1).toLocaleUpperCase() || 'M' }),
    h('span', { class: 'meta' },
      h('span', { class: 'name' }, displayName,
        active && dirty ? h('span', { class: 'dirty-indicator', title: t('editor.unsavedHint') }) : null),
      h('span', { class: 'sub', text: `${count} ${t('list.steps')}` }),
    )))
  }
  if (!items.length) items.push(h('div', { class: 'list-empty', text: t('list.empty') }))
  sidebarHost.replaceChildren(h('aside', { class: 'sidebar' },
    h('div', { class: 'sidebar-head' },
      h('h2', {}, t('list.title'), h('span', { class: 'count', text: String(macros.length) })),
      h('button', {
        class: 'btn ghost new-btn', type: 'button', 'data-role': 'new', disabled: saving || deleting,
        onclick: () => { void requestNew() },
      }, `+ ${t('new')}`),
    ),
    h('div', { class: 'macro-list' }, ...items),
  ))
  app.dataset.dirty = String(dirty)
}

function selectForAction(actionId: string, onChange: (value: string) => void): HTMLSelectElement {
  const select = h('select', {
    class: `select${actionId && !actionAvailable(actionId) ? ' missing' : ''}`,
    'data-role': 'step-select',
    'aria-label': t('editor.selectAction'),
    disabled: saving || deleting,
    onchange: (event: Event) => onChange((event.target as HTMLSelectElement).value),
  })
  select.append(h('option', { value: '', text: t('editor.selectAction'), selected: !actionId }))
  if (actionId && !actionAvailable(actionId)) {
    select.append(h('option', { value: actionId, text: `${t('editor.actionUnavailable')} · ${actionId}`, selected: true }))
  }
  for (const action of actions) {
    select.append(h('option', { value: action.id, text: titleOf(action.title) || action.id, selected: action.id === actionId }))
  }
  return select
}

function renderSteps(): HTMLElement[] {
  const draft = drafts.draft
  const parts: HTMLElement[] = []
  const busy = saving || deleting
  if (!draft.steps.length) {
    parts.push(h('div', { class: 'empty-steps', text: t('editor.emptySteps') }))
  } else {
    const list = h('ol', { class: 'steps' })
    draft.steps.forEach((step, index) => {
      const select = selectForAction(step.actionId, value => {
        editDraft(next => { next.steps[index] = { actionId: value } })
        paintEditor()
      })
      const up = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-up',
        title: t('editor.moveUp'), 'aria-label': t('editor.moveUp'), disabled: busy || index === 0,
        onclick: () => {
          if (index === 0 || index >= draft.steps.length) return
          editDraft(next => {
            const rows = next.steps
            const before = rows[index - 1] as MacroStep
            rows[index - 1] = rows[index] as MacroStep
            rows[index] = before
          })
          paintEditor()
          focusStep(index - 1)
        },
      }, '↑')
      const down = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-down',
        title: t('editor.moveDown'), 'aria-label': t('editor.moveDown'), disabled: busy || index === draft.steps.length - 1,
        onclick: () => {
          if (index >= draft.steps.length - 1) return
          editDraft(next => {
            const rows = next.steps
            const after = rows[index + 1] as MacroStep
            rows[index + 1] = rows[index] as MacroStep
            rows[index] = after
          })
          paintEditor()
          focusStep(index + 1)
        },
      }, '↓')
      const duplicate = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-duplicate',
        title: t('editor.duplicate'), 'aria-label': t('editor.duplicate'), disabled: busy || draft.steps.length >= MAX_STEPS_UI,
        onclick: () => {
          if (draft.steps.length >= MAX_STEPS_UI) return
          editDraft(next => { next.steps.splice(index + 1, 0, clone(next.steps[index] as MacroStep)) })
          paintEditor()
          focusStep(index + 1)
        },
      }, '⧉')
      const remove = h('button', {
        class: 'btn icon ghost danger-icon', type: 'button', 'data-role': 'step-remove',
        title: t('editor.remove'), 'aria-label': t('editor.remove'), disabled: busy,
        onclick: () => {
          editDraft(next => { next.steps.splice(index, 1) })
          paintEditor()
        },
      }, '×')
      list.append(h('li', { class: 'step', 'data-step-index': String(index) },
        h('span', { class: 'step-number', text: String(index + 1) }),
        select,
        h('span', { class: 'step-actions' }, up, down, duplicate, remove),
      ))
    })
    parts.push(list)
  }

  if (actions.length) {
    const addSelect = h('select', {
      class: 'select',
      'data-role': 'add-select',
      'aria-label': t('editor.addPlaceholder'),
      disabled: busy,
      onchange: (event: Event) => { addActionId = (event.target as HTMLSelectElement).value },
    })
    for (const action of actions) {
      addSelect.append(h('option', { value: action.id, text: titleOf(action.title) || action.id, selected: action.id === addActionId }))
    }
    parts.push(h('div', { class: 'add-row' },
      addSelect,
      h('button', {
        class: 'btn', type: 'button', 'data-role': 'add-step',
        disabled: busy || !addActionId || draft.steps.length >= MAX_STEPS_UI,
        onclick: () => {
          if (!addActionId || drafts.draft.steps.length >= MAX_STEPS_UI) return
          const actionId = addActionId
          editDraft(next => { next.steps.push({ actionId }) })
          paintEditor()
          focusStep(drafts.draft.steps.length - 1)
        },
      }, `+ ${t('editor.addAction')}`),
    ))
  } else {
    parts.push(h('p', { class: 'muted', text: t('editor.noActions') }))
  }
  return parts
}

function focusStep(index: number): void {
  const row = editorHost?.querySelector<HTMLElement>(`[data-step-index="${index}"] [data-role="step-select"]`)
  row?.focus()
}

function paintConflict(): void {
  if (!conflictHost) return
  if (!conflict) {
    conflictHost.replaceChildren()
    app.dataset.conflict = ''
    return
  }
  const modified = conflict.kind === 'modified'
  app.dataset.conflict = conflict.kind
  const buttons: HTMLElement[] = []
  if (modified) {
    buttons.push(h('button', { class: 'btn', type: 'button', 'data-role': 'conflict-reload', onclick: () => { void reloadConflict() } }, t('editor.reloadLatest')))
    buttons.push(h('button', { class: 'btn danger', type: 'button', 'data-role': 'conflict-overwrite', onclick: () => { void overwriteConflict() } }, t('editor.overwriteSave')))
  }
  buttons.push(h('button', { class: 'btn', type: 'button', 'data-role': 'conflict-copy', onclick: () => { void saveAsCopy() } }, t('editor.saveAsCopy')))
  if (!modified) {
    buttons.push(h('button', { class: 'btn ghost', type: 'button', 'data-role': 'conflict-discard', onclick: () => { void discardDeletedDraft() } }, t('editor.discardDraft')))
  }
  conflictHost.replaceChildren(h('div', { class: 'conflict-banner', role: 'alert', 'data-role': 'conflict' },
    h('div', { class: 'conflict-copy' },
      h('strong', { text: t('editor.conflictTitle') }),
      h('p', { text: t(modified ? 'editor.conflictModified' : 'editor.conflictDeleted') }),
    ),
    h('div', { class: 'conflict-actions' }, ...buttons),
  ))
}

function paintEditor(): void {
  if (!editorHost) return
  const draft = drafts.draft
  const busy = saving || deleting
  const nameInput = h('input', {
    class: 'input', type: 'text', 'data-role': 'name', value: draft.name,
    placeholder: t('editor.namePlaceholder'), maxlength: '80', 'aria-label': t('editor.name'),
    disabled: busy, spellcheck: 'false', autocomplete: 'off',
    oninput: (event: Event) => editDraft(next => { next.name = (event.target as HTMLInputElement).value }, 'name'),
  })
  const descriptionInput = h('input', {
    class: 'input', type: 'text', 'data-role': 'description', value: draft.description,
    placeholder: t('editor.descriptionPlaceholder'), maxlength: '500', 'aria-label': t('editor.description'),
    disabled: busy, autocomplete: 'off',
    oninput: (event: Event) => editDraft(next => { next.description = (event.target as HTMLInputElement).value }, 'description'),
  })
  conflictHost = h('div', { class: 'conflict-host', 'data-role': 'conflict-host' })
  const card = h('section', { class: 'card editor-card' },
    h('div', { class: 'card-head' },
      h('div', { class: 'card-head-main' },
        h('h2', { 'data-role': 'editor-title', text: draft.name.trim() || t('draft.new') }),
        h('span', { class: 'hint', 'data-role': 'card-hint', text: '' }),
      ),
      h('div', { class: 'head-tools' },
        h('button', {
          class: 'btn icon ghost', type: 'button', 'data-role': 'undo', title: `${t('editor.undo')} (Ctrl+Z)`,
          'aria-label': t('editor.undo'), onclick: () => { void undo() },
        }, '↶'),
        h('button', {
          class: 'btn icon ghost', type: 'button', 'data-role': 'redo', title: `${t('editor.redo')} (Ctrl+Y / Ctrl+Shift+Z)`,
          'aria-label': t('editor.redo'), onclick: () => { void redo() },
        }, '↷'),
      ),
    ),
    conflictHost,
    h('div', { class: 'card-body' },
      h('label', { class: 'field' }, h('span', { text: t('editor.name') }), nameInput),
      h('label', { class: 'field' }, h('span', { text: t('editor.description') }), descriptionInput),
      h('div', { class: 'field-label step-label' }, t('editor.steps'), h('span', { class: 'step-count', text: `${draft.steps.length} / ${MAX_STEPS_UI}` })),
      ...renderSteps(),
      h('div', { class: 'editor-foot' },
        h('span', { class: `dirty-dot${drafts.dirty ? ' dirty' : ''}`, 'data-role': 'dirty', text: drafts.dirty ? t('editor.unsavedHint') : '' }),
        h('button', {
          class: 'btn primary', type: 'button', 'data-role': 'save', disabled: busy || !drafts.dirty || !canPersist || !!conflict,
          onclick: () => { void save() },
        }, saving ? t('editor.saving') : t('editor.save')),
        h('button', { class: 'btn', type: 'button', 'data-role': 'revert', disabled: busy || !drafts.dirty, onclick: () => { void revertDraft() } }, t('editor.revert')),
        h('button', {
          class: 'btn danger', type: 'button', 'data-role': 'delete', disabled: busy || !canPersist || !draft.id,
          onclick: () => { void deleteMacro() },
        }, t('editor.delete')),
      ),
    ),
  )
  editorHost.replaceChildren(card)
  paintConflict()
  paintEditorChrome()
}

function paintEditorChrome(): void {
  if (!editorHost) return
  const draft = drafts.draft
  const dirty = drafts.dirty
  const busy = saving || deleting
  const title = editorHost.querySelector<HTMLElement>('[data-role="editor-title"]')
  if (title) title.textContent = draft.name.trim() || t('draft.new')
  const hint = editorHost.querySelector<HTMLElement>('[data-role="card-hint"]')
  if (hint) hint.textContent = conflict ? t('editor.conflictTitle') : dirty ? t('editor.unsavedHint') : (draft.id ? t('editor.savedHint') : '')
  const dot = editorHost.querySelector<HTMLElement>('[data-role="dirty"]')
  if (dot) {
    dot.textContent = dirty ? t('editor.unsavedHint') : ''
    dot.classList.toggle('dirty', dirty)
  }
  for (const button of editorHost.querySelectorAll<HTMLButtonElement>('[data-role="save"]')) {
    button.disabled = busy || !dirty || !canPersist || !!conflict
    button.textContent = saving ? t('editor.saving') : t('editor.save')
  }
  for (const button of editorHost.querySelectorAll<HTMLButtonElement>('[data-role="revert"]')) button.disabled = busy || !dirty
  for (const button of editorHost.querySelectorAll<HTMLButtonElement>('[data-role="delete"]')) button.disabled = busy || !canPersist || !draft.id
  for (const button of editorHost.querySelectorAll<HTMLButtonElement>('[data-role="undo"]')) button.disabled = busy || history.past.length === 0
  for (const button of editorHost.querySelectorAll<HTMLButtonElement>('[data-role="redo"]')) button.disabled = busy || history.future.length === 0
  for (const field of editorHost.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLButtonElement>('input,select,button')) {
    if (field.matches('[data-role="undo"],[data-role="redo"],[data-role="save"],[data-role="revert"],[data-role="delete"],[data-role="conflict-reload"],[data-role="conflict-overwrite"],[data-role="conflict-copy"],[data-role="conflict-discard"]')) continue
    if (field.matches('input,select')) field.disabled = busy
  }
  const addButton = editorHost.querySelector<HTMLButtonElement>('[data-role="add-step"]')
  if (addButton) addButton.disabled = busy || !addActionId || draft.steps.length >= MAX_STEPS_UI
  const count = editorHost.querySelector<HTMLElement>('.step-count')
  if (count) count.textContent = `${draft.steps.length} / ${MAX_STEPS_UI}`
  app.dataset.dirty = String(dirty)
}

function paintRunner(): void {
  if (!runnerHost) return
  const active = isRunActive()
  const view = runView
  const input = h('textarea', {
    class: 'textarea', 'data-role': 'run-input', placeholder: t('run.inputPlaceholder'),
    'aria-label': t('run.input'), spellcheck: 'false', disabled: active,
    oninput: (event: Event) => { runInput = (event.target as HTMLTextAreaElement).value },
    onkeydown: (event: KeyboardEvent) => {
      if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.isComposing) {
        event.preventDefault()
        void runMacro()
      }
    },
  })
  input.value = runInput

  const label = view.state === 'starting' || view.state === 'running' ? t('run.running')
    : view.state === 'cancelling' ? t('run.cancelling') : `▶ ${t('run.action')}`
  const runButton = h('button', {
    class: 'btn primary', type: 'button', 'data-role': 'run', disabled: active || deleting,
    onclick: () => { void runMacro() },
  }, label)
  const controls: HTMLElement[] = [runButton]
  if (active) {
    controls.push(h('button', {
      class: 'btn', type: 'button', 'data-role': 'run-cancel',
      disabled: view.state === 'starting' || view.state === 'cancelling' || !view.runId,
      onclick: () => { void cancelCurrentRun() },
    }, view.state === 'cancelling' ? t('run.cancelling') : t('run.cancel')))
  }

  const progressNodes: HTMLElement[] = []
  if (active) {
    const total = view.total ?? 0
    const completed = view.completed ?? 0
    let text = t('run.starting')
    if (view.state === 'cancelling') text = t('run.cancelling')
    else if (view.state === 'running') {
      const stepIndex = view.stepIndex ?? 0
      if (stepIndex < total) {
        const action = view.actionId ? actionTitle(view.actionId) : ''
        text = action
          ? tf('run.progressAction', { current: stepIndex + 1, total, action })
          : tf('run.progress', { current: stepIndex + 1, total })
      } else text = t('run.finalizing')
    }
    const percent = total > 0 ? Math.max(0, Math.min(100, Math.round(completed / total * 100))) : 0
    progressNodes.push(h('div', { class: 'run-progress', 'data-role': 'run-progress' },
      h('div', { class: 'progress-track', role: 'progressbar', 'aria-valuemin': '0', 'aria-valuemax': String(total), 'aria-valuenow': String(completed) },
        h('span', { class: 'progress-fill', style: `width:${percent}%` }),
      ),
      h('div', { class: 'progress-text', text }),
      view.state === 'cancelling' ? h('div', { class: 'progress-hint', text: t('run.cancelHint') }) : null,
    ))
  }

  const result = view.result
  const showOutput = view.state === 'completed' && result?.ok === true && typeof result.output === 'string'
  const outputNode = h('pre', {
    class: `run-result${showOutput ? '' : ' placeholder'}`,
    'data-role': 'run-output',
    'aria-label': t('run.output'),
    text: showOutput ? result.output as string : t('run.outputPlaceholder'),
  })

  let errorNode: HTMLElement | undefined
  if (view.state === 'failed') {
    const code = result?.code ?? 'unknown'
    let message = errorMessage(code, result?.detail, result?.actionId)
    if (typeof result?.step === 'number') message = `${tf('run.failedAt', { step: result.step + 1 })} · ${message}`
    errorNode = h('p', { class: 'run-error', role: 'alert', 'data-role': 'run-error', text: message })
  } else if (view.state === 'cancelled') {
    const total = view.total ?? 0
    const completed = result?.completed ?? view.completed ?? 0
    const text = total > 0 ? tf('run.cancelledAfter', { completed, total }) : t('run.cancelled')
    errorNode = h('p', { class: 'run-cancelled', 'data-role': 'run-error', text })
  } else if (view.state === 'unknown') {
    errorNode = h('p', { class: 'run-error', role: 'alert', 'data-role': 'run-error', text: view.errorText || t('run.unknown') })
  }

  let badge: HTMLElement | undefined
  if (view.state !== 'idle') {
    badge = h('span', { class: `run-badge ${view.state}`, 'data-role': 'run-state', text: t(`run.badge.${view.state}`, view.state) })
  }

  runnerHost.replaceChildren(h('section', { class: 'card runner-card' },
    h('div', { class: 'card-head' },
      h('div', { class: 'card-head-main' }, h('h2', { text: t('run.title') }), h('span', { class: 'hint', text: t('run.hint') })),
      badge,
    ),
    h('div', { class: 'card-body' },
      h('label', { class: 'field' }, h('span', { text: t('run.input') }), input),
      h('div', { class: 'add-row runner-actions' }, ...controls),
      ...progressNodes,
      h('div', { class: 'field-label', text: t('run.output') }),
      outputNode,
      errorNode,
    ),
  ))
}

function paintAll(): void {
  paintShell()
  paintSidebar()
  paintEditor()
  paintRunner()
  paintNotice()
}

/* ----------------------------- operations ----------------------------- */

function rememberOwnOp(operationId: string): void {
  lastOwnOps.add(operationId)
  if (lastOwnOps.size > MAX_OWN_OPS) {
    const first = lastOwnOps.values().next().value as string | undefined
    if (first) lastOwnOps.delete(first)
  }
}

async function selectAndPaintOpen(id: string | null, options: { keepRun?: boolean; clearNotice?: boolean } = {}): Promise<void> {
  const found = id ? macros.find(macro => macro.id === id) : undefined
  if (id && !found) {
    showNotice('error', t('error.notFound'))
    return
  }
  const next = found ? draftFromMacro(found) : emptyDraft()
  selectedId = id
  conflict = undefined
  clearHistory()
  if (!actions.some(action => action.id === addActionId)) addActionId = actions[0]?.id ?? ''
  try {
    await drafts.reset(next)
  } catch (error) {
    showNotice('error', errorMessage(errorCode(error)))
    return
  }
  if (options.clearNotice !== false) notice = undefined
  if (!options.keepRun && !isRunActive()) {
    runView = { state: 'idle' }
  }
  paintSidebar()
  paintEditor()
  paintRunner()
  paintNotice()
}

async function adoptRemote(remote: SavedMacro): Promise<void> {
  selectedId = remote.id
  conflict = undefined
  clearHistory()
  await drafts.reset(draftFromMacro(remote))
  paintSidebar()
  paintEditor()
}

async function confirmLeaveDraft(): Promise<boolean> {
  if (!drafts.dirty) return true
  const decision = await chooseDialog(t('editor.unsavedTitle'), t('editor.unsavedBody'), [
    { value: 'cancel', label: t('cancel'), kind: 'quiet' },
    { value: 'discard', label: t('editor.discard'), kind: 'danger' },
    { value: 'save', label: t('editor.save'), kind: 'primary' },
  ])
  if (decision === 'discard') return true
  if (decision === 'save') {
    const ok = await save()
    return ok && !drafts.dirty
  }
  return false
}

async function requestNew(): Promise<void> {
  if (saving || deleting) return
  if (!await confirmLeaveDraft()) return
  await selectAndPaintOpen(null)
}

async function requestSelect(id: string): Promise<void> {
  if (id === selectedId || saving || deleting) return
  if (!await confirmLeaveDraft()) return
  await selectAndPaintOpen(id)
}

async function revertDraft(): Promise<void> {
  if (!drafts.dirty || saving || deleting) return
  const decision = await chooseDialog(t('editor.discardTitle'), t('editor.discardBody'), [
    { value: 'cancel', label: t('cancel'), kind: 'quiet' },
    { value: 'discard', label: t('editor.discard'), kind: 'danger' },
  ])
  if (decision !== 'discard') return
  const id = drafts.draft.id
  if (id) {
    const found = macros.find(macro => macro.id === id)
    if (found) {
      await adoptRemote(found)
      return
    }
  }
  await selectAndPaintOpen(null, { keepRun: true })
}

async function reloadConflict(): Promise<void> {
  if (conflict?.kind === 'modified') {
    const latest = macros.find(macro => macro.id === drafts.draft.id) ?? conflict.remote
    try {
      await adoptRemote(latest)
      showNotice('success', t('editor.conflictReloaded'))
    } catch (error) {
      showNotice('error', errorMessage(errorCode(error)))
    }
  }
}

async function discardDeletedDraft(): Promise<void> {
  await selectAndPaintOpen(macros[0]?.id ?? null, { keepRun: true })
  showNotice('info', t('editor.remoteDeleted'))
}

async function overwriteConflict(): Promise<void> {
  if (conflict?.kind !== 'modified' || saving || deleting) return
  const revision = conflict.remote.revision
  const decision = await chooseDialog(t('editor.conflictOverwriteTitle'), t('editor.conflictOverwriteBody'), [
    { value: 'cancel', label: t('cancel'), kind: 'quiet' },
    { value: 'overwrite', label: t('editor.overwrite'), kind: 'danger' },
  ])
  if (decision !== 'overwrite') return
  await save(revision)
}

async function save(overrideExpectedRevision?: number): Promise<boolean> {
  if (saving || deleting) return false
  if (conflict && overrideExpectedRevision === undefined) {
    showNotice('error', t('error.revisionConflict'))
    return false
  }
  const current = clone(drafts.draft)
  const problem = validateDraft(current)
  if (problem) {
    showNotice('error', problem)
    return false
  }
  if (!canPersist) {
    showNotice('error', t('error.permissionDenied'))
    return false
  }
  saving = true
  notice = undefined
  paintNotice()
  paintEditorChrome()
  let ok = false
  try {
    const macro: Record<string, unknown> = { name: current.name.trim(), description: current.description, steps: current.steps }
    if (current.id) macro.id = current.id
    const args: Record<string, unknown> = { macro }
    const revision = overrideExpectedRevision ?? current.revision
    if (current.id && revision !== null && revision !== undefined) args.expectedRevision = revision
    const raw = await api.command('rmt.macro.save', args)
    if (!isRecord(raw)) throw new Error('invalid')
    if (typeof raw.operationId === 'string') rememberOwnOp(raw.operationId)
    const saved = normalizeSavedMacro(raw.macro)
    if (!saved) throw new Error('invalid')
    macros = normalizeMacros(raw.macros)
    selectedId = saved.id
    conflict = undefined
    clearHistory()
    await drafts.markSaved(draftFromMacro(saved))
    notice = { kind: 'success', text: t('editor.saved') }
    ok = true
  } catch (error) {
    const code = errorCode(error)
    if (code === 'revisionConflict' || code === 'notFound') {
      await pullModelSilently()
      showNotice('error', errorMessage('revisionConflict'))
    } else {
      showNotice('error', errorMessage(code))
    }
  } finally {
    saving = false
    paintSidebar()
    paintEditor()
    paintNotice()
    flushPendingStatePatches()
  }
  return ok
}

async function saveAsCopy(): Promise<void> {
  if (saving || deleting) return
  const current = clone(drafts.draft)
  const problem = validateDraft(current)
  if (problem) {
    showNotice('error', problem)
    return
  }
  if (!canPersist) {
    showNotice('error', t('error.permissionDenied'))
    return
  }
  saving = true
  notice = undefined
  paintNotice()
  paintEditorChrome()
  try {
    const raw = await api.command('rmt.macro.save', {
      macro: { name: current.name.trim(), description: current.description, steps: current.steps },
    })
    if (!isRecord(raw)) throw new Error('invalid')
    if (typeof raw.operationId === 'string') rememberOwnOp(raw.operationId)
    const saved = normalizeSavedMacro(raw.macro)
    if (!saved) throw new Error('invalid')
    macros = normalizeMacros(raw.macros)
    selectedId = saved.id
    conflict = undefined
    clearHistory()
    await drafts.markSaved(draftFromMacro(saved))
    notice = { kind: 'success', text: t('editor.savedAsCopy') }
  } catch (error) {
    showNotice('error', errorMessage(errorCode(error)))
  } finally {
    saving = false
    paintSidebar()
    paintEditor()
    paintNotice()
    flushPendingStatePatches()
  }
}

async function deleteMacro(): Promise<void> {
  if (saving || deleting) return
  const draft = clone(drafts.draft)
  if (!draft.id || !isRevision(draft.revision) || !canPersist) return
  const decision = await chooseDialog(
    t('editor.deleteTitle'),
    drafts.dirty ? t('editor.deleteDirtyBody') : t('editor.deleteBody'),
    [
      { value: 'cancel', label: t('cancel'), kind: 'quiet' },
      { value: 'delete', label: t('editor.deleteConfirm'), kind: 'danger' },
    ],
  )
  if (decision !== 'delete') return
  deleting = true
  notice = undefined
  paintNotice()
  paintEditorChrome()
  let nextId: string | null | undefined
  try {
    const raw = await api.command('rmt.macro.delete', { id: draft.id, expectedRevision: draft.revision })
    if (!isRecord(raw)) throw new Error('invalid')
    if (typeof raw.operationId === 'string') rememberOwnOp(raw.operationId)
    macros = normalizeMacros(raw.macros)
    nextId = macros[0]?.id ?? null
    notice = { kind: 'success', text: t('editor.deleted') }
  } catch (error) {
    const code = errorCode(error)
    if (code === 'revisionConflict' || code === 'notFound') {
      await pullModelSilently()
      showNotice('error', errorMessage('revisionConflict'))
    } else {
      showNotice('error', errorMessage(code))
    }
  } finally {
    deleting = false
  }
  if (nextId !== undefined) {
    await selectAndPaintOpen(nextId, { keepRun: true, clearNotice: false })
    paintNotice()
  } else {
    paintSidebar()
    paintEditor()
    paintNotice()
  }
  flushPendingStatePatches()
}

async function runMacro(): Promise<void> {
  if (isRunActive() || deleting) return
  const current = clone(drafts.draft)
  const problem = validateDraft(current, true)
  if (problem) {
    showNotice('error', problem)
    return
  }
  const input = runInput
  runView = { state: 'starting', total: current.steps.length, startedAt: Date.now(), completed: 0, stepIndex: 0 }
  notice = undefined
  paintNotice()
  paintRunner()
  try {
    const raw = await api.command('rmt.macro.run', {
      steps: current.steps,
      input,
      name: current.name.trim() || undefined,
    })
    if (!isRecord(raw) || typeof raw.runId !== 'string') {
      runView = { state: 'failed', total: current.steps.length, result: normalizeRunResult(raw) }
    } else if (runView.state === 'starting') {
      runView = {
        ...runView,
        runId: raw.runId,
        state: 'running',
        stepIndex: 0,
        total: typeof raw.total === 'number' ? raw.total : current.steps.length,
        actionId: current.steps[0]?.actionId ?? null,
        completed: 0,
      }
    }
  } catch (error) {
    const code = errorCode(error)
    if (['hostTimeout', 'disconnected', 'resultUnknown'].includes(code)) {
      runView = { state: 'unknown', total: current.steps.length, errorText: t('run.unknown') }
    } else {
      runView = { state: 'failed', total: current.steps.length, result: { ok: false, code } }
    }
  }
  paintRunner()
}

async function cancelCurrentRun(): Promise<void> {
  if (!isRunActive()) return
  const runId = runView.runId
  if (!runId || runView.state !== 'running') return
  runView = { ...runView, state: 'cancelling' }
  paintRunner()
  try {
    const raw = await api.command('rmt.macro.cancel', { runId })
    if (!isRecord(raw) || raw.cancelled !== true) {
      if (runView.runId === runId && runView.state === 'cancelling') {
        runView = { ...runView, state: 'running' }
        paintRunner()
      }
    }
  } catch (error) {
    if (runView.runId === runId && runView.state === 'cancelling') {
      runView = { ...runView, state: 'running' }
      paintRunner()
    }
    showNotice('error', errorMessage(errorCode(error)))
  }
}

function handleRunEvent(patch: Record<string, unknown>): void {
  const runId = typeof patch.runId === 'string' ? patch.runId : ''
  if (!runId) return
  if (!isRunActive()) return
  if (runView.runId && runView.runId !== runId) return
  if (!runView.runId) runView = { ...runView, runId }
  const state = patch.state
  if (state === 'running') {
    runView = {
      ...runView,
      runId,
      state: 'running',
      ...(typeof patch.stepIndex === 'number' ? { stepIndex: patch.stepIndex } : {}),
      ...(typeof patch.total === 'number' ? { total: patch.total } : {}),
      ...(typeof patch.completed === 'number' ? { completed: patch.completed } : {}),
      ...(typeof patch.actionId === 'string' || patch.actionId === null ? { actionId: patch.actionId as string | null } : {}),
    }
  } else if (state === 'cancelling') {
    runView = { ...runView, runId, state: 'cancelling' }
  } else if (state === 'completed' || state === 'failed' || state === 'cancelled') {
    const result = normalizeRunResult(patch)
    if (state === 'completed') {
      runView = { ...runView, runId, state: 'completed', result: { ...result, ok: result.ok === true }, completed: result.steps ?? runView.total ?? 0 }
    } else if (state === 'failed') {
      runView = { ...runView, runId, state: 'failed', result: { ...result, ok: false } }
    } else {
      runView = { ...runView, runId, state: 'cancelled', result: { ...result, ok: false, code: 'cancelled' } }
    }
  } else return
  paintRunner()
}

/* --------------------------- remote state sync ------------------------ */

async function reconcileRemoteState(change?: Record<string, unknown>): Promise<void> {
  const draft = clone(drafts.draft)
  const id = draft.id
  if (!id) {
    paintSidebar()
    return
  }
  const found = macros.find(macro => macro.id === id)
  if (!found) {
    if (!drafts.dirty && conflict?.kind !== 'deleted') {
      await selectAndPaintOpen(macros[0]?.id ?? null, { keepRun: true, clearNotice: false })
      showNotice('info', t('editor.remoteDeleted'))
      return
    }
    if (drafts.dirty) setConflict({ kind: 'deleted' })
    paintSidebar()
    paintEditorChrome()
    return
  }
  const remote = draftFromMacro(found)
  if (!drafts.dirty) {
    if (draft.revision !== found.revision || !sameContent(draft, remote)) {
      clearHistory()
      conflict = undefined
      selectedId = found.id
      try {
        await drafts.reset(remote)
      } catch (error) {
        showNotice('error', errorMessage(errorCode(error)))
        return
      }
      paintSidebar()
      paintEditor()
      if (change && change.id === found.id) showNotice('info', t('editor.remoteUpdated'))
    } else {
      if (conflict?.kind === 'modified') setConflict(undefined)
      paintSidebar()
      paintEditorChrome()
    }
  } else {
    if (draft.revision !== found.revision) {
      setConflict({ kind: 'modified', remote: found })
    } else if (conflict?.kind === 'modified') {
      setConflict(undefined)
    }
    paintSidebar()
    paintEditorChrome()
  }
}

function setConflict(next: Conflict | undefined): void {
  conflict = next
  paintConflict()
  paintEditorChrome()
}

function enqueueStatePatch(patch: Record<string, unknown>): void {
  stateQueue = stateQueue.then(async () => {
    if (!Array.isArray(patch.macros)) return
    macros = normalizeMacros(patch.macros)
    await reconcileRemoteState(isRecord(patch.change) ? patch.change : undefined)
  }).catch(error => {
    showNotice('error', errorMessage(errorCode(error)))
  })
}

function handleStatePatch(patch: Record<string, unknown>): void {
  const origin = typeof patch.origin === 'string' ? patch.origin : null
  if (origin && lastOwnOps.has(origin)) {
    lastOwnOps.delete(origin)
    return
  }
  if (saving || deleting) {
    pendingStatePatches.push(patch)
    return
  }
  enqueueStatePatch(patch)
}

function flushPendingStatePatches(): void {
  if (saving || deleting) return
  const queued = pendingStatePatches.splice(0, pendingStatePatches.length)
  for (const patch of queued) handleStatePatch(patch)
}

async function pullModelSilently(): Promise<Model | null> {
  try {
    const raw = await api.command('rmt.macro.snapshot', {})
    if (!isRecord(raw)) throw new Error('invalid')
    const model = normalizeModel(raw)
    macros = model.macros
    actions = model.actions
    canPersist = model.canPersist
    if (!actions.some(action => action.id === addActionId)) addActionId = actions[0]?.id ?? ''
    await reconcileRemoteState()
    return model
  } catch (error) {
    showNotice('error', errorMessage(errorCode(error)))
    return null
  }
}

async function refresh(): Promise<void> {
  if (refreshing) return
  refreshing = true
  if (refreshButton) {
    refreshButton.disabled = true
    refreshButton.textContent = '…'
  }
  try {
    const raw = await api.command('rmt.macro.snapshot', {})
    if (!isRecord(raw)) throw new Error('invalid')
    const model = normalizeModel(raw)
    const actionsChanged = JSON.stringify(actions) !== JSON.stringify(model.actions)
    macros = model.macros
    actions = model.actions
    canPersist = model.canPersist
    if (!actions.some(action => action.id === addActionId)) addActionId = actions[0]?.id ?? ''
    await reconcileRemoteState()
    refreshing = false
    paintAll()
    if (actionsChanged) showNotice('info', t('catalog.updated'))
  } catch (error) {
    showNotice('error', errorMessage(errorCode(error)))
  } finally {
    refreshing = false
    if (refreshButton) {
      refreshButton.disabled = false
      refreshButton.textContent = `↻ ${t('refresh')}`
    }
    if (!editorHost) paintAll()
  }
}

function handleCatalogPatch(patch: Record<string, unknown>): void {
  if (!Array.isArray(patch.actions)) return
  const nextActions: ActionView[] = []
  for (const value of patch.actions) {
    const action = normalizeAction(value)
    if (action) nextActions.push(action)
  }
  const changed = JSON.stringify(actions) !== JSON.stringify(nextActions)
  actions = nextActions
  if (!actions.some(action => action.id === addActionId)) addActionId = actions[0]?.id ?? ''
  if (changed) {
    paintEditor()
    paintRunner()
    showNotice('info', t('catalog.updated'))
  }
}

async function adoptIfClean(): Promise<void> {
  if (reconciling || drafts.dirty || !conflict) return
  reconciling = true
  try {
    if (conflict.kind === 'modified') {
      const latest = macros.find(macro => macro.id === drafts.draft.id) ?? conflict.remote
      if (latest) {
        await adoptRemote(latest)
        showNotice('info', t('editor.remoteUpdated'))
      }
    } else if (conflict.kind === 'deleted') {
      await selectAndPaintOpen(macros[0]?.id ?? null, { keepRun: true, clearNotice: false })
      showNotice('info', t('editor.remoteDeleted'))
    }
  } finally {
    reconciling = false
  }
}

/* ------------------------------ bootstrap ----------------------------- */

function createInitialDraft(): EditorDraft {
  return macros.length ? draftFromMacro(macros[0] as SavedMacro) : emptyDraft()
}

function initialize(): void {
  const model = normalizeModel(api.model)
  macros = model.macros
  actions = model.actions
  canPersist = model.canPersist
  addActionId = actions[0]?.id ?? ''
  drafts = createDraftSession<EditorDraft>(api, {
    create: () => createInitialDraft(),
    restore: state => readDraftSnapshot(state, normalizeDraft),
    encode: draft => draft,
    clone: draft => clone(draft),
    baseline: draft => {
      const found = draft.id ? macros.find(macro => macro.id === draft.id) : undefined
      // Compare only editable content for dirty state. Identity and revision
      // are transport metadata; a close-save can advance the server revision
      // while the persisted UI snapshot still carries the previous one.
      if (found) return { ...clone(draft), name: found.name, description: found.description, steps: clone(found.steps) }
      return { ...clone(draft), name: '', description: '', steps: [] }
    },
  })
  selectedId = drafts.draft.id
  if (selectedId && !macros.some(macro => macro.id === selectedId) && drafts.dirty) {
    conflict = { kind: 'deleted' }
  }
  paintAll()
  if (selectedId && !macros.some(macro => macro.id === selectedId) && !drafts.dirty) {
    void selectAndPaintOpen(macros[0]?.id ?? null, { keepRun: true })
  } else {
    void reconcileRemoteState()
  }
}

api.events.addEventListener('update', (event: Event) => {
  const patch = (event as CustomEvent).detail
  if (!isRecord(patch)) return
  if (patch.kind === 'state') handleStatePatch(patch)
  else if (patch.kind === 'catalog') handleCatalogPatch(patch)
  else if (patch.kind === 'run') handleRunEvent(patch)
})

api.events.addEventListener('environment', (event: Event) => {
  const next = (event as CustomEvent).detail as Environment | undefined
  if (!next) return
  const before = JSON.stringify([env.lang, env.theme, env.density, env.primary, env.texts, env.variables])
  env = next
  const after = JSON.stringify([env.lang, env.theme, env.density, env.primary, env.texts, env.variables])
  if (before !== after) paintAll()
})

document.addEventListener('keydown', event => {
  if (event.defaultPrevented || event.isComposing || event.getModifierState('AltGraph') || dialogOpen()) return
  const ctrl = event.ctrlKey || event.metaKey
  if (!ctrl) return
  const key = event.key.toLowerCase()
  if (key === 's') {
    event.preventDefault()
    void save()
  } else if (key === 'z') {
    event.preventDefault()
    if (event.shiftKey) void redo()
    else void undo()
  } else if (key === 'y') {
    event.preventDefault()
    void redo()
  }
})

initialize()
