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
export async function finishWrites({flushMacros=async()=>true, macrosSaved=()=>true, flushDrafts, writes, unsaved, deleting, save, exit=()=>{}}) {
  const flushed = await flushMacros()
  await Promise.all(writes.values())
  await Promise.all([...unsaved].map(save))
  if (flushDrafts?.() === false || !flushed || writes.size || unsaved.size || deleting?.size || !macrosSaved()) return false
  exit()
  return true
}

// One-time ownership migration for data written before per-plugin storage.
// This is not a read-through alias. Future writes use only the owner's keys.
export function migrateWorkspaceStorage(db){
  const marker='workbench.migrated.workspace.v2'
  if(db.getItem(marker))return
  const oldKeys=Object.keys(db)
  for(const key of oldKeys){
    const id=key.startsWith('ai.drafts.v1.')?'rmt-chat':
      ['sidebar.macroLauncher','sidebar.macroActions','sidebar.macro-library-toggle'].includes(key)?'rmt-macro':
      key==='sidebar.recent-toggle'?'rmt-chat':null
    if(!id)continue
    const dest='workbench.plugin.'+id.length+':'+id+'.storage.'+key
    if(db.getItem(dest)===null)db.setItem(dest,JSON.stringify(db.getItem(key)))
  }
  db.setItem(marker,'1')
}
