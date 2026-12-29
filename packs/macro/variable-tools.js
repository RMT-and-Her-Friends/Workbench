import {h} from '../../sdk/core.js'
import {request} from './bridge.js'
import {detail,notify} from '../../sdk/workspace.js'
import {button,dialog,stepTitle} from './steps.js'
import {variableLinks} from './variable-links.js'

const kinds={read:'读取',write:'写入',delete:'删除'}
export function variableTools({items,active,path,showReferences,save}){
  function list(){
    const item=active()
    return item?.kind==='macro'?variableLinks([item]):[]
  }
  function resolve(link){
    if(link.scope==='shared'){
      return variableLinks(items()).find(v=>v.scope==='shared'&&v.name===link.name)??
        {scope:'shared',name:link.name,path:link.path,refs:[]}
    }
    return variableLinks([link.owner]).find(v=>v.key===link.key)
  }
  function show(link){
    showReferences(link.path,()=>{
      const groups=new Map(),owners=new Map()
      for(const {item,node,order,disabled,kinds:uses} of resolve(link)?.refs??[]){
        if(!groups.has(item.parent))groups.set(item.parent,{path:path(item).slice(0,-1),macros:[]})
        if(!owners.has(item)){
          const owner={id:item.id,name:item.name,hits:[]}
          groups.get(item.parent).macros.push(owner)
          owners.set(item,owner)
        }
        owners.get(item).hits.push({id:node?.id??'$output',title:node?stepTitle(node):'自定义动作返回值',
          order,disabled,usage:uses.map(k=>kinds[k]).join(' · ')})
      }
      return [...groups.values()]
    })
  }
  const tokens=new Map()
  async function rename(selected,suggestion){
    const link=resolve(selected)
    if(!link)return notify('变量已变化，请重新选择。')
    const {name,refs,scope}=link
    const shared=scope==='shared'
    const count=new Set(refs.map(ref=>ref.item)).size
    const origin=link.branch?'分支 '+link.branch:link.frameOrder?'步骤组 '+link.frameOrder:''
    const message=refs.length?'将更新 '+(shared?count+' 个宏中的 ':'')+refs.length+' 处引用。':'当前没有宏引用这个变量。'
    const input=h('input'),error=h('p','ma-warning')
    input.value=suggestion??name
    input.ariaLabel='新变量名'
    input.autocomplete='off'
    input.spellcheck=false
    input.dataset.role='variable-new-name'
    error.dataset.role='variable-rename-error'
    error.role='alert'
    const cancel=button('variable-rename-cancel','取消',()=>d.close())
    const ok=button('variable-rename-save','重命名',submit)
    ok.className='primary'
    const d=dialog('重命名变量',h('div','ma-preview',
      h('strong','',[link.path,origin].filter(Boolean).join(' · ')),input,
      h('p','',message+(shared?'本次会话中的共享值也会保留。':'')),
      error,h('div','ma-buttons',cancel,ok)))
    d.oncancel=e=>{if(d.inert)e.preventDefault()}
    input.oninput=()=>{error.textContent=''}
    input.onkeydown=e=>{
      if(e.key==='Enter'&&!e.isComposing){e.preventDefault();ok.click()}
    }
    input.focus()
    input.select()
    let token
    if(shared){
      ok.disabled=true
      try{
        const {versions}=await request('macro.shared',{op:'versions'})
        const version=Object.hasOwn(versions,name)?versions[name]:null
        token=tokens.get(name)
        if(!token||token.version!==version)token={version}
        ok.disabled=false
      }catch(e){error.textContent=detail(e)}
    }
    async function submit(){
      if(d.inert||ok.disabled)return
      d.inert=true
      try{
        const actor=link.owner??(suggestion!==undefined?link.refs[0]?.item:active())
        const change={key:link.key,scope,from:name,to:input.value,token,actor}
        await save(change)
        d.close()
      }catch(e){error.textContent=e.detail||e.message}
      finally{d.inert=false}
      if(d.open){input.focus();input.select()}
    }
  }
  // Consecutive renames of one value form a chain. An external write gets a
  // different version and must never be overwritten by an old undo entry.
  function moved(change,direction,version){
    const reverse=direction==='undo'
    tokens.delete(reverse?change.to:change.from)
    change.token.version=version
    tokens.set(reverse?change.from:change.to,change.token)
  }
  return {list,show,rename,moved}
}
