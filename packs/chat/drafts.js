// The WebView profile belongs to one workbench data directory. Keep unsent
// text out of chat JSON, search indexes, tool grants and provider requests.
const prefix = 'ai.drafts.v1.'
const validKey = /^(new|chat)\.[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

export function draftBook({uuid,report,storage = () => globalThis.workspaceStorage}) {
  const records = new Map(), dirty = new Set()
  let timer, warned = false
  try {
    const db = storage()
    let damaged = false
    for (let i = 0; i < db.length; i++) {
      const name = db.key(i)
      if (!name?.startsWith(prefix)) continue
      const key = name.slice(prefix.length)
      if (!validKey.test(key)) continue
      try {
        const {text,updated} = JSON.parse(db.getItem(name))
        if (typeof text !== 'string' || !text || !Number.isSafeInteger(updated)) damaged = true
        else records.set(key,{key,text,updated})
      } catch { damaged = true }
    }
    if (damaged) report('部分草稿无法读取，已保留原数据。')
  } catch { report('无法读取本机草稿，请检查本地存储。') }

  function open(chat) {
    const key = chat ? 'chat.'+chat.id : 'new.'+uuid()
    return records.get(key) ?? {key,text:'',updated:0}
  }
  function flush() {
    clearTimeout(timer)
    for (const key of dirty) {
      try {
        const record = records.get(key)
        if (record) storage().setItem(prefix+key,JSON.stringify({text:record.text,updated:record.updated}))
        else storage().removeItem(prefix+key)
        dirty.delete(key)
      } catch {
        if (!warned) report('未能保存草稿变更，请检查本机存储空间。')
        warned = true
      }
    }
    if (!dirty.size) warned = false
    return !dirty.size
  }
  function edit(record,text) {
    if (record.text === text) return
    record.text = text
    record.updated = Date.now()
    if (text) records.set(record.key,record)
    else records.delete(record.key)
    dirty.add(record.key)
    clearTimeout(timer)
    if (text) timer = setTimeout(flush,250)
    else flush()
  }
  return {
    open,edit,flush,
    snapshot:()=>[...records.values()],
    has:chat => records.has('chat.'+chat.id),
    list:query => [...records.values()].filter(item => item.key.startsWith('new.') &&
      (!query || item.text.toLowerCase().includes(query))).sort((a,b) => b.updated - a.updated)
  }
}

// Wait for the current writes, retry unsaved conversations, then check again
// in the same turn. Each workspace is responsible for its own pending work.
export async function finishWrites({flushDrafts,writes,unsaved,deleting,save}){
  await Promise.all(writes.values())
  await Promise.all([...unsaved].map(save))
  return flushDrafts?.()!==false&&!writes.size&&!unsaved.size&&!deleting?.size
}
