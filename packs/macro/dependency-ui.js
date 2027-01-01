import {h} from '../../sdk/core.js'
import {openPluginUpdates,detail,notify} from '../../sdk/workspace.js'
import {button,dialog} from './steps.js'

export const actions={missing:'安装插件…',disabled:'前往启用',offline:'查看服务',changed:'查看版本',
  incompatible:'查看要求',unavailable:'查看版本',unknown:'查看插件',scope:'查看插件',
  blocked:'查看工具设置',unbound:'查看提供方',trust:'查看宏信任'}

export function manageDependency(entry,permissions){
  if(entry.state==='blocked')return permissions(undefined,entry.policy)
  if(entry.state==='trust')return permissions(entry.childId)
  return openPluginUpdates(entry.plugin)
}

export function locationLabel(ref,labels){
  const role=ref.role==='probe'?' · 检测':ref.role==='locator'?' · 定位':''
  const where=ref.trigger||'第 '+ref.order+' 步'
  const caption=ref.inactive?'（已关闭）':''
  return h('bdi','',labels.get(ref.owner),' · '+where+role+caption)
}

export function showDependencies(issues,{permissions,reveal,checkTools,labels,recheck}){
  const status=h('p','','请先处理以下依赖。复检不会运行宏。')
  status.role='status'
  const list=h('div','ma-selection')
  const refresh=button('dependency-recheck','重新检查',async()=>{
    if(refresh.disabled)return
    refresh.disabled=list.inert=true
    const current=()=>d.open&&list.isConnected
    try{
      const next=await recheck()
      if(!current())return
      if(next.length)issues=next
      render(!next.length)
      status.textContent=next.length?'仍有 '+next.length+' 处依赖需核对。':'依赖检查已通过。返回步骤核对后，可手动运行。'
    }catch(error){
      if(current())status.textContent='复检失败。'+(error.detail||error.message||detail(error))
    }finally{refresh.disabled=list.inert=false}
  })
  const content=h('div','ma-preview',status,list,h('div','ma-buttons',refresh))
  content.dataset.role='run-dependencies'
  const d=dialog('运行前检查',content)
  function render(passed){
    list.replaceChildren()
    for(const entry of issues){
      const {state,owner,nodeId,childId,plugin,server,name}=entry
      const target=childId?labels.get(childId):[entry.displayName||plugin,entry.title||name].filter(Boolean).join(' · ')
      const body=h('div','',locationLabel(entry,labels),h('p','',h('bdi','',target)))
      if(plugin)body.append(h('bdi','mp-key',[plugin,server,name].join(' / ')))
      if(!passed)body.append(h('strong','ma-warning',entry.issue),h('p','',entry.reason))
      const locate=button('dependency-locate','返回步骤',()=>{
        d.close()
        reveal(owner,nodeId)
      })
      const row=h('div','mp-dependency',body)
      row.dataset.state=passed?'ready':state
      if(!passed&&actions[state]){
        const review=state==='changed'||state==='unbound'
        row.append(button('dependency-manage',review?'核对宏工具':actions[state],async()=>{
          if(review){
            d.close()
            checkTools(plugin)
          }else try{await manageDependency(entry,permissions)}catch(e){notify(detail(e))}
        }))
      }
      row.append(locate)
      list.append(row)
    }
  }
  render(false)
}
