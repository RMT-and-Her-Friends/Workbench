// The WebView profile belongs to one workbench data directory. Keep unsent
// text out of chat JSON, search indexes, tool grants and provider requests.
const prefix = 'ai.drafts.v1.'
const validKey = /^(new|chat)\.[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

export function draftBook({uuid,report,storage = () => globalThis.workspaceStorage}) {
  const records = new Map(), dirty = new Set()
  const pending = new Map()
  let warned = false
  try {
    const db = storage()
    let damaged = false
    for (let i = 0; i < db.length; i++) {
      const name = db.key(i)
      if (!name?.startsWith(prefix)) continue
      const key = name.slice(prefix.length)
      if (!validKey.test(key)) continue
      try {
        const {text,updated,version} = JSON.parse(db.getItem(name))
        if (typeof text !== 'string' || !text || !Number.isSafeInteger(updated)) damaged = true
        else records.set(key,{key,text,updated,version:Number.isSafeInteger(version)?version:0})
      } catch { damaged = true }
    }
    if (damaged) report('部分草稿无法读取，已保留原数据。')
  } catch { report('无法读取本机草稿，请检查本地存储。') }

  function open(chat) {
    const key = chat ? 'chat.'+chat.id : 'new.'+uuid()
    return records.get(key) ?? {key,text:'',updated:0,version:0}
  }
  // A navigation can destroy the frame before a debounce timer runs.
  // Give the first edit to the owner of local storage immediately. While
  // waiting for its acknowledgement keep only the latest value per key.
  const saved = () => !dirty.size && !pending.size
  function failed(key) {
    dirty.add(key)
    if (!warned) report('未能保存草稿变更，请检查本机存储空间。')
    warned = true
  }
  function write(key) {
    if (pending.has(key)) return
    dirty.delete(key)
    const record = records.get(key)
    let result
    try {
      result = record ? storage().setItem(prefix+key,JSON.stringify({text:record.text,updated:record.updated,version:record.version}))
        : storage().removeItem(prefix+key)
    } catch { failed(key); return }
    if (!result?.then) {
      if (saved()) warned = false
      return
    }
    function settle(ok) {
      pending.delete(key)
      if (dirty.has(key)) write(key)
      else if (!ok) failed(key)
      else if (saved()) warned = false
    }
    pending.set(key,Promise.resolve(result).then(()=>settle(true),()=>settle(false)))
  }
  async function drain() {
    while (pending.size) await Promise.all(pending.values())
    return saved()
  }
  function flush() {
    for (const key of [...dirty]) write(key)
    return pending.size ? drain() : saved()
  }
  function edit(record,text) {
    if (record.text === text) return
    record.version = (record.version??0)+1
    record.text = text
    record.updated = Date.now()
    if (text) records.set(record.key,record)
    else records.delete(record.key)
    dirty.add(record.key)
    write(record.key)
  }
  return {
    open,edit,flush,saved,
    snapshot:()=>[...records.values()],
    has:chat => records.has('chat.'+chat.id),
    list:query => [...records.values()].filter(item => item.key.startsWith('new.') &&
      (!query || item.text.toLowerCase().includes(query))).sort((a,b) => b.updated - a.updated)
  }
}
