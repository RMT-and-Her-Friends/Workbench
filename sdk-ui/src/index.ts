/**
 * Minimal typed view of the workbench UI bridge. It mirrors the public
 * SurfaceBridge contract in ui/shell.d.ts without exposing host internals.
 */

export interface Environment {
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

export interface WorkbenchUiApi {
  readonly view: string
  readonly state: unknown
  readonly dirty: boolean
  readonly model: unknown
  readonly environment: Environment
  readonly events: EventTarget
  snapshot(data: unknown, dirty?: boolean): Promise<void>
  dispatch(data: unknown): Promise<unknown>
  command(id: string, data?: unknown): Promise<unknown>
}

/** Versioned payload stored in a workbench snapshot and passed to `surface.save`. */
export const DRAFT_SNAPSHOT_VERSION = 1

export interface DraftSnapshot {
  v: typeof DRAFT_SNAPSHOT_VERSION
  draft: unknown
}

export interface DraftSessionOptions<T> {
  /** Build the editing value when no snapshot is available (or restore returns undefined). */
  create(state: unknown): T
  /** Restore a draft previously written by this session; return undefined to ignore. */
  restore?(state: unknown): T | undefined
  /** Convert the draft into the small snapshot payload. Defaults to identity. */
  encode?(draft: T): unknown
  /** Deep copy drafts when the caller wants isolation. Defaults to a JSON clone. */
  clone?(draft: T): T
  /**
   * Authoritative saved value used as the dirty baseline. Without this, a
   * restored snapshot is treated as the baseline, so a dirty draft restored
   * after a reload would lose its dirty state. Callers with a saved model
   * should return the saved value matching the draft.
   */
  baseline?(draft: T, state: unknown): T
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function jsonClone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

/**
 * Binds a local editor draft to the public Workbench snapshot/dirty contract.
 *
 * Usage:
 * 1. `const drafts = createDraftSession(api, { create, restore, encode })`
 * 2. Call `await drafts.update(nextDraft)` on every edit. This writes
 *    `{ v: 1, draft }` via `api.snapshot(data, true)`, so the workbench can
 *    confirm before closing and will pass the same payload to the extension
 *    backend's `surface.save` when the user chooses to save on close.
 * 3. After an explicit save succeeds, call `await drafts.markSaved(savedValue)`.
 * 4. For discard/reload, call `await drafts.reset(savedValue)`.
 *
 * The backend `surface.save` handler owns validation, persistence and
 * revision/conflict checks. It must not treat a rejected save as success.
 * Snapshot quota errors from `api.snapshot` are propagated to the caller.
 */
export class DraftSession<T> {
  private value: T
  private baseline: string
  private readonly encode: (draft: T) => unknown
  private readonly clone: (draft: T) => T

  constructor(
    private readonly api: WorkbenchUiApi,
    options: DraftSessionOptions<T>,
  ) {
    this.encode = options.encode ?? (draft => draft)
    this.clone = options.clone ?? jsonClone
    const restored = options.restore?.(api.state)
    this.value = this.clone(restored === undefined ? options.create(api.state) : restored)
    this.baseline = this.fingerprint(options.baseline ? options.baseline(this.value, api.state) : this.value)
  }

  /** Current editing value. Treat as read-only; use update()/reset()/markSaved(). */
  get draft(): Readonly<T> {
    return this.value
  }

  /** True when the current draft differs from the last acknowledged saved value. */
  get dirty(): boolean {
    return this.fingerprint(this.value) !== this.baseline
  }

  /** Current snapshot payload that the host will hand to `surface.save`. */
  get snapshot(): DraftSnapshot {
    return this.payload(this.value)
  }

  /** Apply an edit and synchronously notify the workbench that the draft is dirty. */
  update(next: T | ((current: T) => T)): Promise<void> {
    const value = typeof next === 'function'
      ? (next as (current: T) => T)(this.clone(this.value))
      : next
    this.value = this.clone(value)
    return this.api.snapshot(this.payload(this.value), this.dirty)
  }

  /** Commit the draft after a successful explicit save (clears dirty in the workbench). */
  async markSaved(saved?: T): Promise<void> {
    if (saved !== undefined) this.value = this.clone(saved)
    const committed = this.fingerprint(this.value)
    await this.api.snapshot(this.payload(this.value), false)
    // A concurrent newer edit must stay dirty; only adopt the baseline if the
    // value is still the one whose snapshot was acknowledged.
    if (this.fingerprint(this.value) === committed) this.baseline = committed
  }

  /** Replace the draft with an authoritative value and clear dirty (discard/reload). */
  async reset(saved: T): Promise<void> {
    this.value = this.clone(saved)
    const committed = this.fingerprint(this.value)
    await this.api.snapshot(this.payload(this.value), false)
    if (this.fingerprint(this.value) === committed) this.baseline = committed
  }

  private payload(draft: T): DraftSnapshot {
    const encoded = this.encode(draft)
    // JSON serialization is the actual snapshot transport. Encoding it here
    // catches unsupported values and makes the fingerprint match what is stored.
    return { v: DRAFT_SNAPSHOT_VERSION, draft: JSON.parse(JSON.stringify(encoded)) as unknown }
  }

  private fingerprint(draft: T): string {
    return JSON.stringify(this.payload(draft).draft)
  }
}

export function createDraftSession<T>(
  api: WorkbenchUiApi,
  options: DraftSessionOptions<T>,
): DraftSession<T> {
  return new DraftSession(api, options)
}

/** Read a draft snapshot payload in either UI or backend code. */
export function readDraftSnapshot<T>(
  state: unknown,
  decode: (draft: unknown) => T,
): T | undefined {
  if (
    !isRecord(state) ||
    state.v !== DRAFT_SNAPSHOT_VERSION ||
    !('draft' in state)
  ) {
    return undefined
  }
  return decode(state.draft)
}
