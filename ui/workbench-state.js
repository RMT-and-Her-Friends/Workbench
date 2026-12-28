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
export async function finishWrites({flushMacros, macrosSaved, writes, unsaved, save, exit}) {
  const flushed = await flushMacros()
  await Promise.all(writes.values())
  await Promise.all([...unsaved].map(save))
  if (!flushed || writes.size || unsaved.size || !macrosSaved()) return false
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
  let timer, generation = 0, current = '', ids = new Set()
  function search(query) {
    if (query === current) return
    generation++
    const ticket = generation
    current = query
    clearTimeout(timer)
    ids.clear()
    if (!query) return
    timer = setTimeout(async () => {
      try {
        const result = await request('ai.search',{query})
        if (ticket !== generation) return
        ids = new Set(result)
        changed()
      } catch (error) {
        if (ticket === generation) report(error)
      }
    },delay)
  }
  function matches(chat) {
    return !current || chat.title.toLowerCase().includes(current) ||
      (chat.messages ? chat.messages.some(m => m.content.toLowerCase().includes(current)) : ids.has(chat.id))
  }
  return {search,matches}
}
