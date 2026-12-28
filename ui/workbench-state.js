// All catalog producers (initial read, RPC replies and push events) share
// one revision sequence. An old reply must never undo a newer notification.
export function catalogOrder() {
  let latest = 0
  return revision => {
    if (revision == null) return latest === 0
    if (!Number.isSafeInteger(revision) || revision <= latest) return false
    latest = revision
    return true
  }
}

// The first flush can complete while the chat worker is still saving.
// Recheck both owners after the last await, in the same turn as exit().
export async function finishWrites({flushMacros, macrosSaved, flushDrafts, writes, unsaved, deleting, save, exit}) {
  const flushed = await flushMacros()
  await Promise.all(writes.values())
  await Promise.all([...unsaved].map(save))
  if (flushDrafts?.() === false || !flushed || writes.size || unsaved.size || deleting?.size || !macrosSaved()) return false
  exit()
  return true
}

export function historyReader({request, interruptSteps, selected, report}) {
  let generation = 0
  const pending = new WeakMap()
  function cancel() { generation++ }
  async function open(chat) {
    const ticket = ++generation
    if (!chat.messages) {
      let read = pending.get(chat)
      if (!read) {
        read = request('ai.read',{id:chat.id}).finally(() => pending.delete(chat))
        pending.set(chat,read)
      }
      try {
        const detail = await read
        if (generation !== ticket) return
        for (const message of detail.messages) {
          if (message.status === 'streaming') message.status = 'stopped'
          interruptSteps(message)
        }
        Object.assign(chat,detail)
      } catch (error) {
        if (generation === ticket) report(error)
        return
      }
    }
    selected(chat)
  }
  return {open,cancel}
}

export function historySearch({request, changed, report, delay=160}) {
  let timer, generation = 0, current = '', ids = new Set(), status = 'idle', skipped = 0
  function search(query, retry = true) {
    if (query === current && !(retry && (status === 'failed' || status === 'partial'))) return
    generation++
    const ticket = generation
    current = query
    clearTimeout(timer)
    ids.clear()
    skipped = 0
    status = query ? 'searching' : 'idle'
    if (!query) return
    timer = setTimeout(async () => {
      try {
        const result = await request('ai.search',{query,reportSkipped:true})
        if (ticket !== generation) return
        const matches = Array.isArray(result) ? result : result?.ids
        if (!Array.isArray(matches)) throw new Error('搜索已中断')
        ids = new Set(matches)
        skipped = result.skipped || 0
        status = skipped ? 'partial' : 'complete'
      } catch (error) {
        if (ticket !== generation) return
        status = 'failed'
        report(error)
      }
      changed()
    },delay)
  }
  function matches(chat) {
    return !current || chat.title.toLowerCase().includes(current) ||
      (chat.messages ? chat.messages.some(m => m.content.toLowerCase().includes(current)) : ids.has(chat.id))
  }
  return {search,matches,get status(){return status},get skipped(){return skipped}}
}
