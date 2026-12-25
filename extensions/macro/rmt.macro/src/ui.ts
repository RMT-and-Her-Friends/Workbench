export {}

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

type TitleMap = Record<string, string>

interface ActionView {
  id: string
  title: TitleMap
}

interface MacroStep {
  actionId: string
  config?: Record<string, unknown>
}

interface Macro {
  id?: string | null
  name: string
  description: string
  steps: MacroStep[]
}

interface Model {
  macros: Macro[]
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
}

interface Status {
  kind: 'info' | 'error' | 'success'
  text: string
}

type Child = Node | string | null | undefined | false
type Props = Record<string, unknown>

const api = await window.workbench
const app = document.getElementById('app') as HTMLElement
let env: Environment = api.environment
let macros: Macro[] = []
let actions: ActionView[] = []
let canPersist = true
let selectedId: string | null = null
let draft: Macro = emptyDraft()
let baseline = serialize(draft)
let addActionId = ''
let runInput = ''
let runResult: RunResult | undefined
let running = false
let saving = false
let refreshing = false
let deleteArmed = false
let deleteTimer: number | undefined
let status: Status | undefined

function t(key: string, fallback = key): string {
  return env.texts[key] ?? fallback
}

function emptyDraft(): Macro {
  return { name: '', description: '', steps: [] }
}

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

function serialize(macro: Macro): string {
  return JSON.stringify({
    id: macro.id ?? null,
    name: macro.name,
    description: macro.description,
    steps: macro.steps.map(step => ({ actionId: step.actionId, ...(step.config === undefined ? {} : { config: step.config }) })),
  })
}

function dirty(): boolean {
  return serialize(draft) !== baseline
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function normalizeAction(value: unknown): ActionView | null {
  if (!isRecord(value) || typeof value.id !== 'string' || !value.id) return null
  const title: TitleMap = {}
  if (isRecord(value.title)) {
    for (const [lang, text] of Object.entries(value.title)) if (typeof text === 'string') title[lang] = text
  }
  return { id: value.id, title }
}

function normalizeMacro(value: unknown): Macro | null {
  if (!isRecord(value) || typeof value.id !== 'string' || typeof value.name !== 'string') return null
  const steps: MacroStep[] = []
  if (Array.isArray(value.steps)) {
    for (const raw of value.steps) {
      if (!isRecord(raw) || typeof raw.actionId !== 'string') continue
      const step: MacroStep = { actionId: raw.actionId }
      if (isRecord(raw.config)) step.config = clone(raw.config)
      steps.push(step)
    }
  }
  return {
    id: value.id,
    name: value.name,
    description: typeof value.description === 'string' ? value.description : '',
    steps,
  }
}

function normalizeModel(raw: unknown): Model {
  const record = isRecord(raw) ? raw : {}
  const normalizedMacros: Macro[] = []
  if (Array.isArray(record.macros)) {
    for (const value of record.macros) {
      const macro = normalizeMacro(value)
      if (macro) normalizedMacros.push(macro)
    }
  }
  return {
    macros: normalizedMacros,
    actions: Array.isArray(record.actions) ? record.actions.map(normalizeAction).filter((item): item is ActionView => item !== null) : [],
    invalid: Array.isArray(record.invalid) ? record.invalid.filter((item): item is string => typeof item === 'string') : [],
    canPersist: record.canPersist !== false,
  }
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

function errorMessage(code: string, detail?: string, actionId?: string): string {
  const base = t(`error.${code}`, t('error.unknown'))
  if (code === 'actionUnavailable' && actionId) return `${base} ${actionTitle(actionId)}`
  if (code === 'actionFailed' && actionId) {
    const suffix = detail ? ` (${detail})` : ''
    return `${base} ${actionTitle(actionId)}${suffix}`
  }
  return base
}

function errorCode(error: unknown): string {
  if (isRecord(error) && typeof error.message === 'string' && error.message) return error.message
  if (error instanceof Error && error.message) return error.message
  return 'unknown'
}

function showStatus(kind: Status['kind'], text: string): void {
  status = { kind, text }
}

function editDraft(change: () => void): void {
  change()
  if (status?.kind === 'error') status = undefined
  deleteArmed = false
  updateControls()
  updateDirtyMark()
}

function updateDirtyMark(): void {
  const mark = document.querySelector<HTMLElement>('[data-role="dirty"]')
  if (mark) {
    mark.textContent = dirty() ? t('editor.unsavedHint') : ''
    mark.classList.toggle('dirty', dirty())
  }
  const headHint = document.querySelector<HTMLElement>('[data-role="card-hint"]')
  if (headHint) headHint.textContent = dirty() ? t('editor.unsavedHint') : ''
}

function updateControls(): void {
  const state = dirty()
  const busy = saving || running
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-role="save"]')) {
    button.disabled = busy || !state || !canPersist
    button.textContent = saving ? t('editor.saving') : t('editor.save')
  }
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-role="revert"]')) button.disabled = busy || !state
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-role="delete"]')) {
    button.disabled = busy || !selectedId || !canPersist
    button.textContent = deleteArmed ? t('editor.deleteConfirm') : t('editor.delete')
  }
  for (const button of document.querySelectorAll<HTMLButtonElement>('[data-role="run"]')) button.disabled = busy
}

function disarmDelete(): void {
  deleteArmed = false
  if (deleteTimer !== undefined) {
    window.clearTimeout(deleteTimer)
    deleteTimer = undefined
  }
}

function selectMacro(id: string | null): void {
  disarmDelete()
  selectedId = id
  if (id === null) {
    draft = emptyDraft()
  } else {
    const found = macros.find(macro => macro.id === id)
    if (!found) return
    draft = clone(found)
  }
  baseline = serialize(draft)
  runResult = undefined
  status = undefined
  addActionId = actions[0]?.id ?? ''
  renderAll()
}

function resetDraft(): void {
  disarmDelete()
  if (selectedId !== null) {
    const found = macros.find(macro => macro.id === selectedId)
    draft = found ? clone(found) : emptyDraft()
  } else {
    draft = emptyDraft()
  }
  baseline = serialize(draft)
  runResult = undefined
  status = undefined
  addActionId = actions[0]?.id ?? ''
  renderAll()
}

function applyCatalog(nextActions: ActionView[], nextInvalid: string[]): void {
  actions = nextActions
  void nextInvalid
  if (!actions.some(action => action.id === addActionId)) addActionId = actions[0]?.id ?? ''
}

function requestNew(): void {
  if (dirty()) {
    showStatus('error', t('editor.saveFirst'))
    renderAll()
    return
  }
  selectMacro(null)
}

function requestSelect(id: string): void {
  if (id === selectedId) return
  if (dirty()) {
    showStatus('error', t('editor.saveFirst'))
    renderAll()
    return
  }
  selectMacro(id)
}

async function refresh(): Promise<void> {
  if (refreshing) return
  refreshing = true
  try {
    const raw = await api.command('rmt.macro.snapshot', {})
    const next = normalizeModel(raw)
    macros = next.macros
    canPersist = next.canPersist
    applyCatalog(next.actions, next.invalid)
    if (!dirty()) {
      if (selectedId !== null) {
        const found = macros.find(macro => macro.id === selectedId)
        if (found) {
          draft = clone(found)
          baseline = serialize(draft)
        } else {
          selectedId = null
          draft = emptyDraft()
          baseline = serialize(draft)
        }
      }
    }
    showStatus('info', t('catalog.updated'))
  } catch (error) {
    showStatus('error', errorMessage(errorCode(error)))
  } finally {
    refreshing = false
    renderAll()
  }
}

function validateDraft(forRun = false): string | undefined {
  if (!draft.name.trim()) return t('editor.validationName')
  if (draft.steps.some(step => !step.actionId)) return t('editor.validationSteps')
  if (forRun && !draft.steps.length) return t('run.needStep')
  return undefined
}

async function save(): Promise<void> {
  if (saving || running) return
  const problem = validateDraft()
  if (problem) {
    showStatus('error', problem)
    renderAll()
    return
  }
  if (!canPersist) {
    showStatus('error', t('error.permissionDenied'))
    renderAll()
    return
  }
  saving = true
  status = undefined
  renderAll()
  try {
    const raw = await api.command('rmt.macro.save', { macro: draft })
    if (!isRecord(raw)) throw new Error('invalid')
    const saved = normalizeMacro(raw.macro)
    const nextMacros = Array.isArray(raw.macros) ? raw.macros.map(normalizeMacro).filter((item): item is Macro => item !== null) : []
    if (!saved) throw new Error('invalid')
    macros = nextMacros
    selectedId = saved.id ?? null
    draft = clone(saved)
    baseline = serialize(draft)
    showStatus('success', t('editor.saved'))
  } catch (error) {
    showStatus('error', errorMessage(errorCode(error)))
  } finally {
    saving = false
    disarmDelete()
    renderAll()
  }
}

async function deleteMacro(): Promise<void> {
  if (saving || running) return
  if (!selectedId || !canPersist) return
  if (!deleteArmed) {
    deleteArmed = true
    if (deleteTimer !== undefined) window.clearTimeout(deleteTimer)
    deleteTimer = window.setTimeout(() => {
      deleteArmed = false
      deleteTimer = undefined
      updateControls()
    }, 4000)
    updateControls()
    return
  }
  disarmDelete()
  saving = true
  status = undefined
  renderAll()
  try {
    const raw = await api.command('rmt.macro.delete', { id: selectedId })
    const nextMacros = isRecord(raw) && Array.isArray(raw.macros)
      ? raw.macros.map(normalizeMacro).filter((item): item is Macro => item !== null)
      : []
    macros = nextMacros
    if (macros.length) {
      selectedId = macros[0]?.id ?? null
      draft = clone(macros[0] as Macro)
    } else {
      selectedId = null
      draft = emptyDraft()
    }
    baseline = serialize(draft)
    runResult = undefined
    showStatus('success', t('editor.deleted'))
  } catch (error) {
    showStatus('error', errorMessage(errorCode(error)))
  } finally {
    saving = false
    renderAll()
  }
}

async function runMacro(): Promise<void> {
  if (running || saving) return
  const problem = validateDraft(true)
  if (problem) {
    showStatus('error', problem)
    renderAll()
    return
  }
  running = true
  status = undefined
  runResult = undefined
  renderAll()
  try {
    const raw = await api.command('rmt.macro.run', { steps: draft.steps, input: runInput })
    if (isRecord(raw)) {
      runResult = {
        ok: raw.ok === true,
        ...(typeof raw.output === 'string' ? { output: raw.output } : {}),
        ...(typeof raw.code === 'string' ? { code: raw.code } : {}),
        ...(typeof raw.actionId === 'string' ? { actionId: raw.actionId } : {}),
        ...(typeof raw.step === 'number' ? { step: raw.step } : {}),
        ...(typeof raw.detail === 'string' ? { detail: raw.detail } : {}),
        ...(typeof raw.steps === 'number' ? { steps: raw.steps } : {}),
      }
    } else {
      runResult = { ok: false, code: 'invalid' }
    }
  } catch (error) {
    runResult = { ok: false, code: errorCode(error) }
  } finally {
    running = false
    renderAll()
  }
}

function renderHeader(): HTMLElement {
  return h('header', { class: 'topbar' },
    h('div', { class: 'topbar-title' },
      h('h1', { text: t('title') }),
      h('p', { text: t('app.subtitle') }),
    ),
    h('button', { class: 'btn', type: 'button', disabled: refreshing, onclick: () => { void refresh() } }, `↻ ${t('refresh')}`),
  )
}

function renderSidebar(): HTMLElement {
  const items: HTMLElement[] = []
  if (selectedId === null) {
    items.push(h('div', { class: 'macro-item selected' },
      h('span', { class: 'glyph', text: '+' }),
      h('span', { class: 'meta' },
        h('span', { class: 'name', text: draft.name.trim() || t('draft.new') }),
        h('span', { class: 'sub', text: `${draft.steps.length} ${t('list.steps')}` }),
      ),
    ))
  }
  for (const macro of macros) {
    const active = macro.id === selectedId
    items.push(h('button', {
      class: `macro-item${active ? ' selected' : ''}`,
      type: 'button',
      title: macro.name,
      onclick: () => requestSelect(macro.id as string),
    },
    h('span', { class: 'glyph', text: macro.name.trim().slice(0, 1).toLocaleUpperCase() || 'M' }),
    h('span', { class: 'meta' },
      h('span', { class: 'name', text: macro.name }),
      h('span', { class: 'sub', text: `${macro.steps.length} ${t('list.steps')}` }),
    )))
  }
  if (!items.length) items.push(h('div', { class: 'list-empty', text: t('list.empty') }))
  return h('aside', { class: 'sidebar' },
    h('div', { class: 'sidebar-head' },
      h('h2', { text: t('list.title') }),
      h('button', { class: 'btn ghost', type: 'button', onclick: requestNew }, `+ ${t('new')}`),
    ),
    h('div', { class: 'macro-list' }, ...items),
  )
}

function selectForAction(actionId: string, onChange: (value: string) => void, selectClass = 'select'): HTMLSelectElement {
  const select = h('select', { class: `${selectClass}${actionId && !actionAvailable(actionId) ? ' missing' : ''}`, onchange: (event: Event) => onChange((event.target as HTMLSelectElement).value) })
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
  const parts: HTMLElement[] = []
  if (!draft.steps.length) {
    parts.push(h('div', { class: 'empty-steps', text: t('editor.emptySteps') }))
  } else {
    const list = h('ol', { class: 'steps' })
    draft.steps.forEach((step, index) => {
      const select = selectForAction(step.actionId, value => {
        editDraft(() => { step.actionId = value })
        renderAll()
      })
      select.setAttribute('aria-label', t('editor.selectAction'))
      select.setAttribute('data-role', 'step-select')
      const up = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-up', title: t('editor.moveUp'), 'aria-label': t('editor.moveUp'), disabled: index === 0,
        onclick: () => {
          if (index === 0) return
          editDraft(() => {
            const rows = draft.steps
            const before = rows[index - 1] as MacroStep
            rows[index - 1] = step
            rows[index] = before
          })
          renderAll()
        },
      }, '↑')
      const down = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-down', title: t('editor.moveDown'), 'aria-label': t('editor.moveDown'), disabled: index === draft.steps.length - 1,
        onclick: () => {
          if (index === draft.steps.length - 1) return
          editDraft(() => {
            const rows = draft.steps
            const after = rows[index + 1] as MacroStep
            rows[index + 1] = step
            rows[index] = after
          })
          renderAll()
        },
      }, '↓')
      const remove = h('button', {
        class: 'btn icon ghost', type: 'button', 'data-role': 'step-remove', title: t('editor.remove'), 'aria-label': t('editor.remove'),
        onclick: () => {
          editDraft(() => { draft.steps.splice(index, 1) })
          renderAll()
        },
      }, '×')
      list.append(h('li', { class: 'step' },
        h('span', { class: 'step-number', text: String(index + 1) }),
        select,
        h('span', { class: 'step-actions' }, up, down, remove),
      ))
    })
    parts.push(list)
  }

  if (actions.length) {
    const addSelect = h('select', {
      class: 'select',
      'data-role': 'add-select',
      'aria-label': t('editor.addPlaceholder'),
      onchange: (event: Event) => { addActionId = (event.target as HTMLSelectElement).value },
    })
    for (const action of actions) {
      addSelect.append(h('option', { value: action.id, text: titleOf(action.title) || action.id, selected: action.id === addActionId }))
    }
    parts.push(h('div', { class: 'add-row' },
      addSelect,
      h('button', {
        class: 'btn', type: 'button', 'data-role': 'add-step', disabled: !addActionId,
        onclick: () => {
          if (!addActionId) return
          editDraft(() => { draft.steps.push({ actionId: addActionId }) })
          addActionId = actions[0]?.id ?? ''
          renderAll()
        },
      }, `+ ${t('editor.addAction')}`),
    ))
  } else {
    parts.push(h('p', { class: 'muted', text: t('editor.noActions') }))
  }
  return parts
}

function renderEditor(): HTMLElement {
  const nameInput = h('input', {
    class: 'input', type: 'text', 'data-role': 'name', value: draft.name, placeholder: t('editor.namePlaceholder'), maxlength: '80',
    'aria-label': t('editor.name'),
    oninput: (event: Event) => {
      const value = (event.target as HTMLInputElement).value
      editDraft(() => { draft.name = value })
    },
  })
  const descriptionInput = h('input', {
    class: 'input', type: 'text', 'data-role': 'description', value: draft.description, placeholder: t('editor.descriptionPlaceholder'), maxlength: '500',
    'aria-label': t('editor.description'),
    oninput: (event: Event) => {
      const value = (event.target as HTMLInputElement).value
      editDraft(() => { draft.description = value })
    },
  })
  const headTitle = draft.name.trim() || t('draft.new')
  const editCard = h('section', { class: 'card' },
    h('div', { class: 'card-head' },
      h('h2', { text: headTitle }),
      h('span', { class: 'hint', 'data-role': 'card-hint', text: dirty() ? t('editor.unsavedHint') : '' }),
    ),
    h('div', { class: 'card-body' },
      h('label', { class: 'field' }, h('span', { text: t('editor.name') }), nameInput),
      h('label', { class: 'field' }, h('span', { text: t('editor.description') }), descriptionInput),
      h('div', { class: 'field-label', text: t('editor.steps') }),
      ...renderSteps(),
      h('div', { class: 'editor-foot' },
        h('span', { class: 'dirty-dot', 'data-role': 'dirty', text: dirty() ? t('editor.unsavedHint') : '' }),
        h('button', {
          class: 'btn primary', type: 'button', 'data-role': 'save', disabled: saving || running || !dirty() || !canPersist,
          onclick: () => { void save(); },
        }, saving ? t('editor.saving') : t('editor.save')),
        h('button', {
          class: 'btn', type: 'button', 'data-role': 'revert', disabled: saving || running || !dirty(),
          onclick: resetDraft,
        }, t('editor.revert')),
        h('button', {
          class: 'btn danger', type: 'button', 'data-role': 'delete', disabled: saving || running || !selectedId || !canPersist,
          onclick: () => { void deleteMacro(); },
        }, deleteArmed ? t('editor.deleteConfirm') : t('editor.delete')),
      ),
    ),
  )
  return editCard
}

function renderRunner(): HTMLElement {
  const input = h('textarea', {
    class: 'textarea', 'data-role': 'run-input', placeholder: t('run.inputPlaceholder'), 'aria-label': t('run.input'), spellcheck: 'false',
    oninput: (event: Event) => { runInput = (event.target as HTMLTextAreaElement).value },
  })
  input.value = runInput
  let outputNode: HTMLElement
  let errorNode: HTMLElement | undefined
  if (runResult?.ok) {
    outputNode = h('pre', { class: 'run-result', 'data-role': 'run-output', text: runResult.output ?? '' })
  } else {
    outputNode = h('pre', { class: 'run-result placeholder', 'data-role': 'run-output', text: t('run.outputPlaceholder') })
  }
  if (runResult && !runResult.ok) {
    errorNode = h('p', { class: 'run-error', role: 'alert', text: errorMessage(runResult.code ?? 'unknown', runResult.detail, runResult.actionId) })
  }
  return h('section', { class: 'card' },
    h('div', { class: 'card-head' },
      h('h2', { text: t('run.title') }),
      h('span', { class: 'hint', text: t('run.hint') }),
    ),
    h('div', { class: 'card-body' },
      h('label', { class: 'field' }, h('span', { text: t('run.input') }), input),
      h('div', { class: 'add-row' },
        h('button', {
          class: 'btn primary', type: 'button', 'data-role': 'run', disabled: running || saving,
          onclick: () => { void runMacro(); },
        }, running ? t('run.running') : `▶ ${t('run.action')}`),
      ),
      h('div', { class: 'field-label', text: t('run.output') }),
      outputNode,
      errorNode,
    ),
  )
}

function renderNotice(): HTMLElement | undefined {
  if (!status) return undefined
  return h('div', { class: `notice ${status.kind === 'info' ? '' : status.kind}`, role: status.kind === 'error' ? 'alert' : 'status' },
    h('span', { text: status.text }),
  )
}

function renderMain(): HTMLElement {
  const notice = renderNotice()
  const editor = renderEditor()
  const runner = renderRunner()
  return h('main', { class: 'main' },
    notice,
    h('div', { class: 'editor-wrap' },
      h('div', { class: 'editor-grid' }, editor, runner),
    ),
  )
}

function renderAll(): void {
  const banner = canPersist
    ? undefined
    : h('div', { class: 'banner', role: 'status' }, h('span', { text: t('storage.unavailable') }))
  const children: Node[] = [renderHeader(), h('div', { class: 'layout' }, renderSidebar(), renderMain())]
  if (banner) children.splice(1, 0, banner)
  app.replaceChildren(...children)
}

function initialize(): void {
  const model = normalizeModel(api.model)
  macros = model.macros
  canPersist = model.canPersist
  applyCatalog(model.actions, model.invalid)
  if (macros.length) {
    selectedId = macros[0]?.id ?? null
    draft = clone(macros[0] as Macro)
  } else {
    selectedId = null
    draft = emptyDraft()
  }
  baseline = serialize(draft)
  addActionId = actions[0]?.id ?? ''
  renderAll()
}

api.events.addEventListener('update', (event: Event) => {
  const patch = (event as CustomEvent).detail
  if (!isRecord(patch) || patch.kind !== 'catalog') return
  const nextActions = Array.isArray(patch.actions) ? patch.actions.map(normalizeAction).filter((item): item is ActionView => item !== null) : actions
  applyCatalog(nextActions, Array.isArray(patch.invalid) ? patch.invalid.filter((item): item is string => typeof item === 'string') : [])
  if (!dirty()) {
    if (selectedId !== null) {
      const found = macros.find(macro => macro.id === selectedId)
      if (found) {
        const fresh = clone(found)
        if (fresh.id === draft.id) baseline = serialize(fresh)
      }
    }
  }
  if (!status || status.kind === 'info') showStatus('info', t('catalog.updated'))
  renderAll()
})

api.events.addEventListener('environment', (event: Event) => {
  const next = (event as CustomEvent).detail as Environment | undefined
  if (!next) return
  const before = JSON.stringify([env.lang, env.theme, env.density, env.primary, env.texts, env.variables])
  env = next
  const after = JSON.stringify([env.lang, env.theme, env.density, env.primary, env.texts, env.variables])
  if (before !== after) renderAll()
})

initialize()
