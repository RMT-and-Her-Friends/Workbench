// Pick one command from the original key target, before any action can move
// focus or rebuild the editor. Undefined keeps native editing and dialog keys.
const navigation = new Map([
  ['n','chat.new'],['b','sidebar.toggle'],['k','chat.search'],[',','settings.open'],['j','journal.toggle'],
])
const batch = new Map([['a','all'],['c','copy'],['x','cut'],['v','paste'],['g','group']])

export function shortcut(e, context) {
  if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || e.altKey) return
  const {area, role, macro, editable, overlay, finding, running, selecting} = context
  const key = e.key.toLowerCase(), mod = e.ctrlKey || e.metaKey
  const escape = key === 'escape', enter = key === 'enter'
  if (area === 'modal') return
  if (mod && e.shiftKey && key === 'l') return 'launcher.toggle'
  if (area === 'launcher') return
  if (mod && !e.shiftKey && navigation.has(key)) return navigation.get(key)
  if (mod && e.shiftKey && (key === 'f' || key === 'h'))
    return key === 'h' ? 'library.replace' : 'library.find'
  if (area === 'journal') return escape ? 'journal.close' : undefined
  if (role === 'search') {
    if (escape) return 'chat.leaveSearch'
    if (enter && !mod) return 'chat.searchAgain'
    return
  }
  if (role === 'composer' && enter && !e.shiftKey) return 'chat.send'
  if (area === 'extension') return escape ? 'extension.close' : undefined
  if (macro && mod && !e.shiftKey && (key === 'f' || key === 'h'))
    return key === 'h' ? 'steps.replace' : 'steps.find'
  if (area === 'library') {
    if (escape) return 'library.close'
    if (enter && role === 'library-find') return 'library.jump'
    if (enter && role === 'library-replace') return 'library.replaceOne'
    return
  }
  if (escape && overlay) return 'side.close'
  if (area === 'side') {
    if (role === 'macro-search') {
      if (escape) return 'actions.leave'
      if (enter && !mod && !e.shiftKey) return 'actions.insert'
    }
    if (escape && role === 'chat-tool-search') return 'tools.leave'
    return
  }
  if (area === 'steps') {
    if (escape) return 'steps.close'
    if (enter && role === 'step-replace') return 'steps.replaceOne'
    if (enter && (role === 'step-find' || mod)) return e.shiftKey ? 'steps.prev' : 'steps.next'
    return
  }
  if (area === 'chat') return escape ? 'chat.stop' : undefined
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

function region(target, macro) {
  if (document.querySelector('dialog[open],:popover-open') || target.closest('[role=dialog],.ext-approval')) return 'modal'
  if (target.closest('#macro-launcher')) return 'launcher'
  if (target.closest('#journal')) return 'journal'
  if (target.closest('#side-extension,#extension-page')) return 'extension'
  if (target.closest('#ms-library-find,[data-role=library-find-tab]')) return 'library'
  if (target.closest('#workbench-side,[data-role=right-sidebar-toggle]')) return 'side'
  if (target.closest('.mc-find')) return 'steps'
  if (target.closest('aside,header') && !target.closest('[data-macro-id][aria-current=true]')) return 'navigation'
  if (document.body.classList.contains('extension-mode')) return 'extension'
  return macro ? 'editor' : 'chat'
}

export function createCommands() {
  const actions = new Map()
  function execute(id) {
    const action = actions.get(id)
    if (!action || !action.enabled()) return false
    action.run()
    return true
  }
  function register(id, run, enabled = () => true) {
    if (actions.has(id)) throw new Error('Duplicate command '+id)
    actions.set(id,{run,enabled})
  }
  function bind(id, button, run) {
    register(id,run,()=>!button.disabled && !button.hidden && !button.closest('[inert]'))
    button.onclick = () => execute(id)
  }
  function dispatch(e, context) {
    const id = shortcut(e,context)
    if (!id) return
    // A held key can move focus after the first press (e.g. Esc closing
    // search). Never dispatch the repeats to the newly exposed workspace.
    const action = actions.get(id)
    const enabled = action?.enabled()
    if (!enabled && id.startsWith('batch.')) return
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
      const macro = document.body.classList.contains('macro-mode')
      const area = region(target,macro)
      if (area === 'modal') return
      const editable = target.isContentEditable || !!target.closest('input,textarea,select')
      const state = e.key === 'Escape' ? readState(area) : {}
      dispatch(e,{...state,area,macro,editable,role:target.dataset.role})
    },true)
  }
  return {register,bind,execute,dispatch,listen}
}
