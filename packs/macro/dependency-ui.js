import {h} from '../../sdk/core.js'
import {openPluginUpdates,detail,notify} from '../../sdk/workspace.js'
import {button,dialog} from './steps.js'
import {explainCondition} from './task-provider.js'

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

export function showAutomations(rows,{labels,reveal,recheck,revoke}){
  const list=h('div','ma-preview')
  list.dataset.role='automation-list'
  const d=dialog('自动归档授权',list)
  d.addEventListener('close',()=>list.remove(),{once:true})
  const status={blocked:'自动执行受阻',ready:'已授权',revoked:'已撤销'}
  function field(name,text){
    const el=h('p','',text)
    el.dataset.role='automation-'+name
    return el
  }
  for(const row of rows){
    const {macroId,ownerId,nodeId,state,order}=row
    const title=h('strong','',h('bdi','',labels.get(macroId)),' · '+status[state])
    const actions=h('div','ma-buttons')
    const section=h('section','',title)
    Object.assign(section.dataset,{role:'automation-item',state,macroId,ownerId,nodeId})
    const original=field('original',row.original.join('\n')||'未记录可核对的原范围。')
    const scope=h('details','',h('summary','','原授权范围'),original)
    scope.open=state==='blocked'
    section.append(scope)
    if(row.change)section.append(field('change',row.change))
    if(nodeId){
      const location=order?'第 '+order+' 步 · '+(row.tool||nodeId):'原步骤已不存在'
      section.append(field('location',h('bdi','',labels.get(ownerId)||ownerId,' · '+location)))
    }
    if(row.action)section.append(field('action',row.action))
    function add(name,text,run){
      actions.append(button('automation-'+name,text,()=>{d.close();run()}))
    }
    if(order)add('locate','定位步骤',()=>reveal(ownerId,nodeId))
    add('open','查看原任务',()=>reveal(macroId))
    if(revoke&&row.grantId&&!row.revoked)add('revoke','撤销自动授权',()=>revoke(row))
    add('recheck','重新核对触发器',()=>recheck(macroId))
    section.append(actions)
    list.append(section)
  }
}

export function showDependencies(issues,{permissions,reveal,checkTools,labels,recheck,reviewStep,openMacroAgent}){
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
      if(!passed&&['blocked','disabled','changed'].includes(state)){
        if(openMacroAgent)body.append(explainCondition('dependency',state,button,openMacroAgent))
        if(reviewStep)body.append(button('dependency-history','核对此步骤的历史写入',()=>{
          // Both views share the dialog. Wait for its pending close event.
          d.addEventListener('close',()=>reviewStep(entry),{once:true})
          d.close()
        }))
      }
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
