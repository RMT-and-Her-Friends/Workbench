// The shell and workspaces built with this layout share its key bindings.
export function workbenchKeys(local={}){
  return {
    region:target=>region(target,local.region),
    resolve:(e,context)=>resolve(e,context,local.resolve),
    allowDefault:local.allowDefault
  }
}

function resolve(e,context,local){
  const {area,overlay}=context
  const key=e.key.toLowerCase()
  if (area!=='launcher' && (e.ctrlKey||e.metaKey) && !e.shiftKey) {
    if(key==='b')return 'sidebar.toggle'
    if(key==='j')return 'journal.toggle'
  }
  if(key==='escape'){
    if(area==='journal')return 'journal.close'
    if(area==='extension')return 'extension.close'
    if(overlay && area!=='launcher' && area!=='library')return 'side.close'
  }
  return local?.(e,context)
}

function region(target,custom) {
  if (target.closest('.ext-approval')) return 'modal'
  if (target.closest('#journal')) return 'journal'
  if (target.closest('#side-extension,#extension-page')) return 'extension'
  const local=custom?.(target)
  if(local)return local
  if (target.closest('#workbench-side,[data-role=right-sidebar-toggle]')) return 'side'
  if (target.closest('aside,header')) return 'navigation'
  if (document.body.classList.contains('extension-mode')) return 'extension'
  return 'content'
}
