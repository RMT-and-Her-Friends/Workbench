// Commands are local to the current document. A workspace can supply
// its own shortcut resolver without registering commands in the shell.
export function shortcut(e, context, resolve) {
  const {area,overlay}=context
  if (e.defaultPrevented || e.isComposing || e.keyCode===229 || e.altKey || area==='modal') return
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
  return resolve?.(e,context)
}

function region(target,custom) {
  if (document.querySelector('dialog[open],:popover-open') || target.closest('[role=dialog],.ext-approval')) return 'modal'
  if (target.closest('#journal')) return 'journal'
  if (target.closest('#side-extension,#extension-page')) return 'extension'
  const local=custom?.(target)
  if(local)return local
  if (target.closest('#workbench-side,[data-role=right-sidebar-toggle]')) return 'side'
  if (target.closest('aside,header')) return 'navigation'
  if (document.body.classList.contains('extension-mode')) return 'extension'
  return 'content'
}

export function createCommands() {
  const actions = new Map()
  let keymap={}
  function setKeymap(value){keymap=value}
  function execute(id) {
    const action = actions.get(id)
    if (!action || !action.enabled()) return false
    action.run()
    return true
  }
  function register(id, run, enabled = () => true) {
    if (actions.has(id)) throw new Error('Duplicate command '+id)
    actions.set(id,{run,enabled})
    return ()=>actions.delete(id)
  }
  function bind(id, button, run) {
    const release=register(id,run,()=>!button.disabled && !button.hidden && !button.closest('[inert]'))
    button.onclick = () => execute(id)
    return release
  }
  function dispatch(e, context) {
    const id = shortcut(e,context,keymap.resolve)
    if (!id) return
    // A held key can move focus after the first press (e.g. Esc closing
    // search). Never dispatch the repeats to the newly exposed workspace.
    const action = actions.get(id)
    const enabled = action?.enabled()
    if (!action || !enabled && id.startsWith('batch.')) return
    e.preventDefault()
    e.stopPropagation()
    if (enabled && !e.repeat) action.run()
  }
  function listen(readState) {
    document.addEventListener('keydown', e => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || document.body.inert) return
      if (e.key !== 'Escape' && e.key !== 'Enter' && e.key !== 'Delete' && !e.ctrlKey && !e.metaKey) return
      const [origin] = e.composedPath()
      const target = origin instanceof Element ? origin : document.body
      const area = region(target,keymap.region)
      if (area === 'modal') return
      const editable = target.isContentEditable || !!target.closest('input,textarea,select')
      const state = e.key === 'Escape' ? readState(area) : {}
      dispatch(e,{...state,area,editable,role:target.dataset.role})
    },true)
  }
  return {setKeymap,register,bind,execute,dispatch,listen}
}
