// Commands are local to the current document. A workspace can supply
// its own shortcut resolver without registering commands in the shell.
export function shortcut(e, context, resolve) {
  if (e.defaultPrevented || e.isComposing || e.keyCode===229 || e.altKey || context.area==='modal') return
  return resolve?.(e,context)
}

// 文档内的即时操作使用当前标识。已经展示的菜单和按钮必须核对原注册，
// 即使同一个安装在同一个窗口内重新挂载，也不能继承旧回调。
export function commandDirectory(){
  const entries=new Map()
  function register(id,run,available,identity={},metadata={}){
    if(entries.has(id))throw new Error('Duplicate command '+id)
    const registration=Array.from(crypto.getRandomValues(new Uint32Array(4))).join('-')
    const target=Object.freeze({...identity,operation:id,registration})
    const item={...metadata,id,run,available,target}
    entries.set(id,item)
    return ()=>entries.get(id)===item&&entries.delete(id)
  }
  function resolve(id){
    const item=entries.get(id)
    return item?.available()?item:undefined
  }
  function listCommands(){
    return [...entries.values()].filter(c=>c.available()).map(({id,label,role,icon,slot,target})=>
      ({id,label,role,icon,slot,target}))
  }
  function invokeCommand(target,...args){
    const item=resolve(target?.operation)
    if(!item||Object.keys(item.target).some(key=>item.target[key]!==target[key]))
      throw new Error('命令已变化，请刷新后重试。')
    return item.run(...args)
  }
  return {entries,register,resolve,listCommands,invokeCommand}
}

export function createCommands() {
  const {entries,register:add,resolve,listCommands,invokeCommand}=commandDirectory()
  let keymap={}
  function setKeymap(value){keymap=value}
  function execute(id) {
    const action=resolve(id)
    if(!action)return false
    action.run()
    return true
  }
  function register(id, run, enabled = () => true) {
    return add(id,run,enabled,{scope:'document'})
  }
  function bind(id, button, run) {
    const release=register(id,run,()=>!button.disabled && !button.hidden && !button.closest('[inert]'))
    const bound=entries.get(id)
    const click=()=>entries.get(id)===bound&&execute(id)
    button.onclick=click
    return ()=>{
      if(button.onclick===click)button.onclick=null
      release()
    }
  }
  function dispatch(e, context) {
    const id = shortcut(e,context,keymap.resolve)
    if (!id) return
    // A held key can move focus after the first press (e.g. Esc closing
    // search). Never dispatch the repeats to the newly exposed workspace.
    const action=resolve(id)
    if (!entries.has(id) || !action && keymap.allowDefault?.(id)) return
    e.preventDefault()
    e.stopPropagation()
    if (action && !e.repeat) action.run()
  }
  function listen(readState) {
    document.addEventListener('keydown', e => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || document.body.inert) return
      if (e.key !== 'Escape' && e.key !== 'Enter' && e.key !== 'Delete' && !e.ctrlKey && !e.metaKey) return
      const [origin] = e.composedPath()
      const target = origin instanceof Element ? origin : document.body
      if(document.querySelector('dialog[open],:popover-open')||target.closest('[role=dialog]'))return
      const area = keymap.region?.(target)??'content'
      if (area === 'modal') return
      const editable = target.isContentEditable || !!target.closest('input,textarea,select')
      const state = e.key === 'Escape' ? readState(area) : {}
      dispatch(e,{...state,area,editable,role:target.dataset.role})
    },true)
  }
  return {setKeymap,register,bind,execute,dispatch,listen,listCommands,invokeCommand}
}
