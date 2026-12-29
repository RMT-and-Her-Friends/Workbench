export function region(target){
  if (target.closest('#macro-launcher')) return 'launcher'
  if (target.closest('#ms-library-find,[data-role=library-find-tab]')) return 'library'
  if (target.closest('.mc-find')) return 'steps'
  if (target.closest('#workbench-side,[data-role=right-sidebar-toggle]')) return 'side'
  if (target.closest('aside,header') && !target.closest('[data-macro-id][aria-current=true]')) return 'navigation'
  if (document.body.classList.contains('macro-mode')) return 'editor'
}
const batch = new Map([['a','all'],['c','copy'],['x','cut'],['v','paste'],['g','group']])

export function resolve(e, context) {
  const {area, role, editable, finding, running, selecting} = context
  const key = e.key.toLowerCase(), mod = e.ctrlKey || e.metaKey
  const escape = key === 'escape', enter = key === 'enter'
  if (area === 'modal') return
  if (mod && e.shiftKey && key === 'l') return 'launcher.toggle'
  if (area === 'launcher') return
  const macro=context.macro??document.body.classList.contains('macro-mode')
  if (mod && e.shiftKey && (key === 'f' || key === 'h'))
    return key === 'h' ? 'library.replace' : 'library.find'
  if (macro && mod && !e.shiftKey && (key === 'f' || key === 'h'))
    return key === 'h' ? 'steps.replace' : 'steps.find'
  if (area === 'library') {
    if (escape) return 'library.close'
    if (enter && role === 'library-find') return 'library.jump'
    if (enter && role === 'library-replace') return 'library.replaceOne'
    return
  }
  if (area === 'side') {
    if (role === 'macro-search') {
      if (escape) return 'actions.leave'
      if (enter && !mod && !e.shiftKey) return 'actions.insert'
    }
    return
  }
  if (area === 'steps') {
    if (escape) return 'steps.close'
    if (enter && role === 'step-replace') return 'steps.replaceOne'
    if (enter && (role === 'step-find' || mod)) return e.shiftKey ? 'steps.prev' : 'steps.next'
    return
  }
  if (!macro || area !== 'editor') return
  if (escape) {
    if (finding && !running) return 'steps.close'
    if (running) return 'macro.stop'
    if (selecting) return 'batch.clear'
    return 'actions.cancel'
  }
  if (mod && !e.shiftKey && enter) return 'macro.run'
  if (mod && !e.shiftKey && key === 's') return 'macro.save'
  if (editable || running) return
  if (mod && key === 'z') return e.shiftKey ? 'macro.redo' : 'macro.undo'
  if (mod && key === 'y' && !e.shiftKey) return 'macro.redo'
  if (mod && key === 'g' && e.shiftKey) return 'batch.ungroup'
  if (mod && !e.shiftKey && batch.has(key)) return 'batch.'+batch.get(key)
  if (!mod && key === 'delete') return 'batch.delete'
}

// Preserve native editing when no batch action is available.
export const allowDefault=id=>id.startsWith('batch.')
