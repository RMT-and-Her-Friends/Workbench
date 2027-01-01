import {detail,notify} from '../../sdk/workspace.js'
import {h} from '../../sdk/core.js'
import {request,features} from './bridge.js'
import {bindingTools,button,stepTitle,describe} from './steps.js'
import {walkSteps} from './action-links.js'
import {followOption,reviewImport} from './action-defaults.js'
import {validateArgs} from './fields.js'
import {exportPackage,importPackage} from './package-graph.js'
import {inspectPackage,packImages,checkImages,unpackImages} from './package-resources.js'

import {actions,locationLabel,manageDependency} from './dependency-ui.js'

function section(title,rows,open=false){
  const list=h('div','ma-selection')
  for(const row of rows)list.append(typeof row==='string'?h('div','',h('bdi','',row)):row)
  const part=h('details','mp-section',h('summary','',title),list)
  part.open=open
  return part
}
function contents(items,info){
  const byId=new Map(items.map(i=>[i.id,i]))
  function label(item){
    const path=[]
    for(let p=item;p;p=byId.get(p.parent))path.unshift(p.name)
    return path.join(' / ')
  }
  const targets=new Map(items.filter(i=>i.kind==='macro').map(i=>[i.id,label(i)]))
  const rows=items.map(item=>{
    if(item.kind==='folder')return h('div','mp-folder',h('bdi','',label(item)),h('small','','文件夹'))
    const head=h('summary','',h('bdi','',label(item)),h('small','',item.steps.length+' 步'+(item.action?' · 自定义动作':'')))
    const view=h('details','mp-steps',head)
    view.ontoggle=()=>{
      if(!view.open||view.children.length>1)return
      walkSteps(item.steps,(n,order,inactive)=>{
        const line=[order,stepTitle(n),describe(n,targets)].filter(Boolean).join(' · ')
        view.append(h('p',inactive?'ma-disabled':'',(inactive?'已禁用 · ':'')+line))
      })
    }
    return view
  })
  const count=targets.size+' 个宏 · '+(items.length-targets.size)+' 个文件夹 · '+info.steps+' 步'
  const panel=section(count,rows,true)
  panel.dataset.role='package-contents'
  return panel
}

function dependencyPanel(items,dependencies,diagnostics){
  const names=new Map(items.map(i=>[i.id,i.name]))
  const panel=section('',[],dependencies.some(t=>t.issue))
  panel.dataset.role='package-dependencies'
  const heading=panel.firstChild,list=panel.lastChild
  const status=h('p')
  status.role='status'
  const refresh=button('package-recheck','复检依赖',()=>recheck())
  if(diagnostics)heading.after(h('div','mp-check',status,refresh))
  const rows=dependencies.map((t,index)=>{
    const row=h('div','mp-dependency')
    row.dataset.plugin=t.plugin
    const name=h('bdi'),key=h('bdi','mp-key'),reason=h('p')
    const references=h('div')
    const details=h('details','mp-changes')
    const state=h('strong')
    const manage=button('package-manage','',()=>recheck(index))
    row.append(h('div','',name,key,reason,references,details),state,manage)
    list.append(row)
    return entry=>{
      name.textContent=[entry.displayName||entry.plugin,entry.title||entry.name].join(' · ')
      key.textContent=[entry.plugin,entry.server,entry.name].join(' / ')
      reason.textContent=entry.reason||''
      references.replaceChildren(...entry.problems.map(ref=>h('p','',locationLabel(ref,names),
        ref.state!==entry.state?' · '+ref.issue:'')))
      row.dataset.state=entry.state
      state.className=entry.issue?'ma-warning':''
      state.textContent=entry.issue||'可用'
      manage.hidden=!diagnostics||!actions[entry.state]
      manage.textContent=actions[entry.state]||''
      details.hidden=!entry.changes.length
      if(!details.hidden){
        details.replaceChildren(h('summary','','核对 '+entry.changes.length+' 处引用'),
          h('p','','导入会保留原定义。运行前请逐项核对参数和本机工具，确认后再采用新定义。'))
        for(const {owner,location,role,recorded} of entry.changes){
          const suffix=role==='probe'?' · 检测':role==='locator'?' · 定位':''
          details.append(h('p','',h('bdi','',names.get(owner)), ' · '+location+suffix+(recorded?'':' · 未记录原定义')))
        }
      }else details.replaceChildren()
    }
  })
  function render(tools){
    dependencies=tools
    const issues=tools.filter(t=>t.issue).length
    heading.textContent='所需工具 · '+tools.length+' 项'+(issues?'，'+issues+' 项需核对':'')
    tools.forEach((tool,index)=>rows[index](tool))
    return issues
  }
  async function recheck(index){
    const dialog=panel.closest('dialog')
    if(!dialog?.open||refresh.disabled)return
    const submit=dialog.querySelector('[data-role=action-confirm]')
    const current=()=>dialog.open&&panel.isConnected
    refresh.disabled=submit.disabled=true
    try{
      if(index!==undefined){
        const entry=dependencies[index]
        await manageDependency(entry,diagnostics.permissions)
        if(entry.state==='blocked'||!current())return
      }
      status.textContent='正在核对本机工具…'
      const {tools,inventory}=await diagnostics.catalog(true)
      if(!current())return
      const issues=render(inspectPackage(items,tools,inventory).dependencies)
      status.textContent=issues?'已复检，仍有 '+issues+' 项需核对。':'已复检，所需工具均可用。'
    }catch(error){
      if(current())status.textContent='复检失败，保留上次结果。'+(error.detail||error.message||detail(error))
    }finally{
      if(current()){
        refresh.disabled=submit.disabled=false
        const target=list.children[index]?.lastChild
        if(!target||target.hidden)refresh.focus()
        else target.focus()
      }
    }
  }
  render(dependencies)
  return panel
}

function dependencies(items,info,diagnostics){
  const panel=h('div','mp-package')
  if(info.dependencies.length)panel.append(dependencyPanel(items,info.dependencies,diagnostics))
  if(info.calls.length&&diagnostics){
    const labels=new Map(items.map(item=>[item.id,item.name]))
    const rows=info.calls.map(ref=>h('div','',locationLabel(ref,labels),' → ',h('bdi','',labels.get(ref.childId))))
    panel.append(section('子宏待信任 · 下一步核对本批导入的宏',rows,true))
  }
  return panel
}

function overview(items,info,diagnostics){
  const panel=h('div','mp-package',contents(items,info))
  panel.append(dependencies(items,info,diagnostics))
  if(info.triggers)panel.append(h('p','',info.triggers+' 条触发器配置均以关闭状态保留。'))
  if(info.dynamic)panel.append(h('p','ma-warning',info.dynamic+' 处图片由运行参数或变量提供，请另外准备。'))
  return panel
}

export function packageTools({diagnostics,items,settings,uuid,preview,sharedNames,snapshot,appendPackage}){
  async function share(item){
    try{
      const revision=await snapshot()
      const data=exportPackage({items:items(),root:item?.id??null})
      const {tools,inventory}=await diagnostics.catalog()
      const info=inspectPackage(data.items,tools,inventory)
      const panel=overview(data.items,info)
      const selected=new Set(data.items.map(m=>m.id))
      const follow=followOption(items().filter(m=>selected.has(m.id)))
      panel.append(follow.label)
      const boxes=[]
      if(info.images.size){
        const count=h('summary')
        const list=h('div','ma-selection')
        function update(){
          count.textContent='随包附带图片 · 已选 '+boxes.filter(b=>b.checked).length+' / '+boxes.length
        }
        for(const [path,refs] of info.images){
          const check=h('input')
          check.type='checkbox'
          check.dataset.role='package-image'
          check.onchange=update
          boxes.push(check)
          list.append(h('label','',check,h('bdi','',path),h('small','',refs.length+' 处')))
        }
        const images=h('details','mp-section',count,
          h('p','','仅在导出时读取勾选的本机 PNG 或 JPEG。未勾选的图片保留原路径。'),list)
        images.open=true
        update()
        panel.append(images)
      }
      preview('导出宏包 · '+data.name,'导出',async()=>{
        const paths=[...info.images.keys()].filter((_,i)=>boxes[i].checked)
        if(revision!==await snapshot())throw Error('宏库已变化，请重新打开导出预览。')
        const bundle=follow.check.checked?exportPackage({items:items(),root:item?.id??null,follow:true}):data
        const {path}=await request('macro.exportPackage',{...packImages(bundle,tools,paths),revision})
        return path
      },panel,h('p','','包含引用的子宏、参数、备注和预设。分享前请检查路径、图片和敏感内容。共享变量的当前值、插件和授权不随包导出。'))
    }catch(error){notify(error.detail||error.message||detail(error))}
  }

  async function open(data){
    const revision=await snapshot()
    const shared=await sharedNames()
    const plan=importPackage({data,items:items(),uuid,shared})
    // Refreshing a plugin must not reinterpret which image fields the user
    // reviewed. Keep the original editors through the resource transaction.
    const {tools,inventory}=await diagnostics.catalog()
    const review=reviewImport(plan,settings(),bindingTools,validateArgs)
    const info=inspectPackage(plan.items,tools,inventory)
    const resources=data.resources===undefined?[]:data.resources
    const external=checkImages(info.images,resources)
    if(resources.length&&!features.importImages)throw Error('当前宏服务无法导入带图片资源的宏包。')
    const panel=overview(plan.items,info,diagnostics)
    if(review.changes.length)panel.append(section('跟随导入环境的参数',review.changes,true))
    const linked=resources.filter(r=>r.shared===true).length
    if(linked)panel.append(h('p','',linked+' 张共享图片将在本次导入的宏之间保持关联，更新不会影响原库。'))
    if(resources.length)panel.append(h('p','',resources.length+' 张图片将在确认时校验，另存到新的宏资源目录并更新引用。'))
    if(external.length)panel.append(section('未附带图片 · '+external.length+' 个原路径需核对',external,true))
    if(plan.renames.length){
      const changes=plan.renames.map(({kind,from,to})=>({shared:'共享变量',macro:'宏',folder:'文件夹'})[kind]+' · '+from+' → '+to)
      panel.append(section('重名处理 · 仅修改导入内容',changes,true))
    }
    preview('导入宏包 · '+data.name,'保留宏',()=>appendPackage(plan,revision,async()=>{
      review.verify()
      if(!resources.length)return {items:plan.items}
      const {ticket,paths}=await request('macro.prepareImages',{resources})
      return {ticket,items:unpackImages(plan.items,tools,resources,paths)}
    }),panel,h('p','','可先保留宏，稍后处理依赖。确认信任不会更改工具授权或自动运行。触发器默认关闭，不覆盖已有宏。'))
  }
  return {open,exportPackage:share,async dependencies(items){
    const {tools,inventory}=await diagnostics.catalog()
    return dependencies(items,inspectPackage(items,tools,inventory),diagnostics)
  }}
}
