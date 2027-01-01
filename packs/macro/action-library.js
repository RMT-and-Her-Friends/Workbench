import {h} from '../../sdk/core.js'
import {role,notify,detail} from '../../sdk/workspace.js'
import {request,features} from './bridge.js'
import {dialog,button,branches,isLoop,stepTitle,describe,contributions} from './steps.js'
import {packageTools} from './package-ui.js'
import {planLegacy} from './legacy-import.js'
import {editAction,definitionIssue} from './action.js'
import {parseLiteral,validateArgs} from './fields.js'
import {followOption,reviewImport} from './action-defaults.js'
import {exportAction,importAction,extractAction} from './action-compose.js'
import {findCalls,planEdit,walkSteps} from './action-links.js'

function preview(title,label,submit,...content){
  const error=h('p','ma-warning')
  const ok=button('action-confirm',label,async()=>{
    ok.disabled=true
    error.textContent=''
    d.inert=true
    try{
      const result=await submit()
      if(result===false)error.textContent='保存失败，请检查宏库并重试。'
      else if(typeof result==='string'){
        const output=h('input')
        output.readOnly=true
        output.value=result
        const pack=result.endsWith('.macro.json')?'宏包':'动作包'
        output.ariaLabel=pack+'路径'
        output.onfocus=()=>output.select()
        d.querySelector('h2').textContent='已导出'+pack
        d.querySelector('.ma-preview').replaceChildren(h('p','','分享前请检查文件内容。'),output,
          h('div','ma-buttons',button('action-done','完成',()=>d.close())))
        d.inert=false
        output.select()
      }else d.close()
    }catch(e){error.textContent=e.detail||e.message||detail(e)}
    finally{d.inert=false;ok.disabled=false}
  })
  ok.className='primary'
  const cancel=button('action-cancel','取消',()=>d.close())
  const d=dialog(title,h('div','ma-preview',...content,error,h('div','ma-buttons',cancel,ok)))
  d.oncancel=e=>{if(d.inert)e.preventDefault()}
  return ok
}

function summary(items){
  const list=h('div','ma-selection')
  for(const item of items){
    const issue=definitionIssue(item.action)
    if(issue)throw new Error(item.name+' · '+issue)
    list.append(h('div','',h('strong','',item.name),h('small','',item.steps.length+' 步')))
  }
  return list
}

async function legacyFile(file){
  if(!file.size||file.size>32*1024*1024)throw new Error('请选择不超过 32 MiB 的非空旧配置。')
  const reader=new FileReader()
  const data=await new Promise((resolve,reject)=>{
    reader.onload=()=>resolve(reader.result.slice(reader.result.indexOf(',')+1))
    reader.onerror=()=>reject(new Error('无法读取选中的旧配置。'))
    reader.readAsDataURL(file)
  })
  return request('macro.decodeLegacy',{data})
}

async function sharedNames(){
  const {versions}=await request('macro.shared',{op:'versions'})
  return Object.keys(versions)
}

function previewLegacy(plan,items,submit,triggerName){
  const list=h('div','ma-selection ma-legacy')
  const conflicts=h('div','ma-selection')
  const bindingHint=h('p','ma-warning','同名共享变量默认只在导入的宏中改名。勾选「共用原名」后，运行这些宏可能读取、覆盖或删除已有值。')
  const info=h('p')
  const targets=new Map(plan.entries.map(e=>[e.item.id,e.path]))
  const ids=new Set(targets.keys())
  const boxes=[],detailsViews=[]
  const chooseAll=button('legacy-all','全选',()=>choose(true))
  const clear=button('legacy-none','清空',()=>choose(false))
  const head=h('div','ma-legacy-head',info,chooseAll,clear)
  for(const {item,path,review,warnings} of plan.entries){
    const box=h('input')
    box.type='checkbox'
    box.dataset.role='legacy-select'
    box.checked=true
    box.onchange=()=>{
      if(box.checked)ids.add(item.id)
      else ids.delete(item.id)
      update()
    }
    boxes.push([item.id,box])
    const status=review?'待核对 · 已禁用':item.triggers?.length?item.triggers.map(triggerName).join('、')+' · 已关闭':'可导入'
    const label=h('label','',box,h('bdi','',path),h('small',review?'ma-warning':'',status))
    const details=h('details','',h('summary','','查看步骤'+(warnings.length?' · '+warnings.length+' 条提示':'')))
    const render=()=>{
      if(!details.open)return
      details.replaceChildren(details.firstChild)
      for(const text of warnings)details.append(h('p','ma-warning',text))
      walkSteps(item.steps,(node,order,disabled)=>{
        const text=[order,stepTitle(node),describe(node,targets)].filter(Boolean).join(' · ')
        details.append(h('p',disabled?'ma-disabled':'',text))
      })
    }
    details.ontoggle=render
    detailsViews.push(render)
    list.append(h('section','',label,details))
  }
  const warnings=plan.warnings.length?h('details','ma-warning',h('summary','','配置提示 · '+plan.warnings.length),
    ...plan.warnings.map(text=>h('p','',text))):null
  const ok=preview('导入旧版配置','导入',async()=>{
    const names=await sharedNames()
    if(plan.recheck(items(),names)){
      update()
      for(const render of detailsViews)render()
      throw new Error('共享变量名称已变化，已更新预览。请核对后再次导入。')
    }
    return submit(plan.selection(ids))
  },
    h('p','','将新建文件夹「'+plan.root.name+'」，自动带入引用的子宏。所有触发器默认关闭。不能完整转换的宏和依赖它们的宏会整组禁用，请核对后再启用。'),
    warnings,head,list,bindingHint,conflicts)
  function choose(all){
    ids.clear()
    for(const [id,box] of boxes){
      box.checked=all
      if(all)ids.add(id)
    }
    update()
  }
  function update(){
    const chosen=plan.selection(ids)
    const selected=new Set(chosen.macros.map(m=>m.id))
    for(const [id,box] of boxes)box.indeterminate=!box.checked&&selected.has(id)
    info.textContent='已选 '+ids.size+' / '+plan.entries.length+
      (selected.size>ids.size?' · 另含 '+(selected.size-ids.size)+' 个子宏':'')
    ok.disabled=!selected.size
    ok.textContent='导入 '+selected.size+' 个宏'
    conflicts.replaceChildren()
    bindingHint.hidden=conflicts.hidden=!chosen.conflicts.length
    for(const {name,alternative,shared,kinds} of chosen.conflicts){
      const box=h('input'),mapping=h('bdi')
      box.type='checkbox'
      box.dataset.role='legacy-share'
      box.checked=shared
      const describeName=()=>{mapping.textContent=box.checked?name:name+' → '+alternative}
      describeName()
      box.onchange=()=>{
        plan.share(name,box.checked)
        describeName()
        for(const render of detailsViews)render()
      }
      const usage=kinds.map(k=>({read:'读取',write:'写入',delete:'删除'})[k]).join('、')
      conflicts.append(h('label','',box,h('small','','共用原名'),mapping,h('small','',usage)))
    }
  }
  update()
}

function confirmImpact(plan){
  return new Promise(resolve=>{
    let accepted=false
    const list=h('div','ma-selection',...plan.locations.map(s=>h('div','',s)))
    const cancel=button('impact-cancel','返回修改',()=>d.close())
    const save=button('impact-confirm','仍然保存',()=>{accepted=true;d.close()})
    save.className='primary'
    const d=dialog('检查参数变更',h('div','ma-preview',
      h('strong','',plan.warnings.join('、')),
      h('p','','以下位置可能需要调整。已填写的值会保留，参数不匹配时调用或触发可能失败。'),
      list,h('div','ma-buttons',cancel,save)))
    d.addEventListener('close',()=>resolve(accepted),{once:true})
    cancel.focus()
  })
}

export function actionLibrary({diagnostics,items,settings,uuid,pickers,select,reveal,commit,path,triggerName,snapshot,appendPackage}){
  const packages=packageTools({diagnostics,items,settings,uuid,preview,sharedNames,snapshot,appendPackage})
  if(features.exportPackage)role('macro-export-all').onclick=()=>packages.exportPackage(null)
  function references(item){
    const calls=findCalls(items(),item)
    const count=new Set(calls.map(c=>c.owner)).size
    return {count,show(){
      const list=h('div','mc-choices ma-references')
      const title=count?count+' 个宏 · '+calls.length+' 处调用':'暂时没有宏调用此动作。'
      const d=dialog('引用「'+item.name+'」的宏',h('p','',title),list)
      for(const {owner,node,order,disabled} of calls){
        const label=path(owner)
        const info='步骤 '+order+' · '+(node.mode==='async'?'异步':'同步')+(disabled?' · 已禁用':'')
        const row=button('action-reference',h('span','',label),()=>{
          d.close()
          select(owner,true)
          reveal(node)
        },'macro')
        row.append(h('small','',info))
        row.dataset.macroId=owner.id
        row.dataset.step=node.id
        row.title=label+' · '+info
        list.append(row)
      }
    }}
  }

  function configure(item){
    editAction({item,pickers,uuid,async save(action,names){
      let plan
      try{
        plan=planEdit({item,action,names,calls:findCalls(items(),item),path,triggerName})
      }catch(error){return error.message}
      if(plan.locations.length&&!await confirmImpact(plan))return false
      if(!await commit(item,plan.apply,plan))return '保存失败，请检查宏库并重试。'
      if(names.size)notify('参数已更名，已同步更新相关引用。')
    }})
  }

  function exportBundle(item){
    try{
      const data=exportAction({item,items:items()})
      const list=summary(data.items)
      const selected=new Set(data.items.map(m=>m.id))
      const {check,label}=followOption(items().filter(m=>selected.has(m.id)))
      const version=JSON.stringify(exportAction({item,items:items(),follow:true}))
      list.append(label)
      preview('导出自定义动作','导出',async()=>{
        const current=exportAction({item,items:items(),follow:true})
        if(JSON.stringify(current)!==version)throw Error('动作已变化，请重新预览。')
        const {path}=await request('macro.exportAction',check.checked?current:data)
        return path
      },list,h('p','','包含所引用的宏、步骤、参数和预设。分享前请检查是否含有隐私信息。触发器、授权和插件本体不随包导出。'))
    }catch(e){notify(e.message||detail(e))}
  }

  const file=role('macro-bundle')
  if(!features.legacy){
    file.accept='.json'
    role('macro-import').title='导入宏包或自定义动作'
  }
  if(features.importPackage)role('macro-import').onclick=()=>file.click()
  file.onchange=async()=>{
    const source=file.files[0]
    file.value=''
    if(!source)return
    try{
      if(/\.(rmt|ini|toml)$/i.test(source.name)){
        if(!features.legacy)throw Error('当前宏服务未提供旧版配置导入。')
        const message=h('p','','正在本机检查配置和子宏引用…')
        const progress=dialog('读取旧版配置',message)
        progress.oncancel=null
        let data,names,revision
        try{
          data=await legacyFile(source)
          revision=await snapshot()
          names=await sharedNames()
          if(!progress.open||!message.isConnected)return
        }finally{if(message.isConnected)progress.close()}
        const tools=contributions().filter(s=>s.group!=='external'&&!s.blocked)
        const plan=planLegacy({data,filename:source.name,items:items(),uuid,tools,sharedNames:names})
        previewLegacy(plan,items,selection=>appendPackage(selection,revision),triggerName)
        return
      }
      if(source.size>32*1024*1024)throw new Error('请选择不超过 32 MiB 的宏包或动作包。')
      const {value:data,error}=parseLiteral((await source.text()).replace(/^\uFEFF/,''),'json')
      if(error)throw new Error('无法读取宏包或动作包。'+error)
      if(data?.format==='rmt-workbench-library')return await packages.open(data)
      const revision=await snapshot()
      const shared=await sharedNames()
      const plan=importAction({data,items:items(),uuid,shared})
      const review=reviewImport(plan,settings(),contributions,validateArgs)
      const list=summary(plan.items)
      for(const line of review.changes)list.append(h('p','',line))
      for(const {from,to} of plan.renames)
        list.append(h('div','',h('bdi','','共享变量 · '+from+' → '+to)))
      const dependencies=await packages.dependencies(plan.items)
      preview('导入自定义动作','保留宏',()=>appendPackage(plan,revision,()=>{review.verify();return plan}),list,dependencies,
        h('p','','作为新宏添加，不覆盖原有内容，不导入触发器。确认信任不会更改工具授权或自动运行。'))
    }catch(e){notify(e.detail||e.message||detail(e))}
  }

  function extract(item,selection){
    const name=h('input'),choices=h('div','ma-selection'),hint=h('p')
    const targets=new Map(items().map(m=>[m.id,m.name]))
    name.dataset.role='action-title'
    name.ariaLabel='动作名称'
    const names=new Set(items().filter(m=>m.parent===item.parent).map(m=>m.name))
    name.value='新建动作'
    for(let i=2;names.has(name.value);i++)name.value='新建动作 '+i
    let plan
    const rows=[]
    function update(){
      plan=null
      ok.disabled=true
      for(const row of rows)row.box.checked=selection?.list===row.list&&row.index>=selection.start&&row.index<=selection.end
      hint.className=''
      if(!selection){hint.textContent='选择同一分支的起止步骤，将自动选中中间步骤。';return}
      try{
        const {list,start,end}=selection
        plan=extractAction({item,list,start,count:end-start+1,name:name.value,uuid,isLoop})
        const {inputs,output}=plan.action.action
        hint.textContent=['将 '+(end-start+1)+' 步替换为一次调用',inputs.length?'传入 '+inputs.map(p=>p.name).join('、'):'',output?'返回 '+output:''].filter(Boolean).join(' · ')
        ok.disabled=false
      }catch(e){hint.className='ma-warning';hint.textContent=e.message}
    }
    function visit(list,prefix=''){
      list.forEach((node,index)=>{
        const order=prefix+(index+1)
        const box=h('input')
        box.type='checkbox'
        box.dataset.step=node.id
        rows.push({box,list,index})
        box.onchange=()=>{
          if(!box.checked){
            if(selection.start===selection.end)selection=null
            else if(index===selection.start)selection.start++
            else selection.end=index-1
          }else if(selection?.list===list){
            selection.start=Math.min(index,selection.start)
            selection.end=Math.max(index,selection.end)
          }else selection={list,start:index,end:index}
          update()
        }
        const text=h('span','',stepTitle(node),node.disabled?'（已停用）':'')
        const info=describe(node,targets)
        if(info)text.append(h('small','','　'+info))
        text.title=text.textContent
        choices.append(h('label','',box,h('small','',order),text))
        for(const b of branches(node))visit(b.steps,order+b.suffix+'.')
      })
    }
    visit(item.steps)
    const ok=preview('封装步骤','封装',async()=>{
      const {action,call}=plan
      const {list,start,end}=selection
      if(!await commit(item,()=>{
        const original=list.splice(start,end-start+1,call)
        items().push(action)
        return ()=>{items().splice(items().indexOf(action),1);list.splice(start,1,...original)}
      },{created:action}))return false
      reveal(call)
      notify('已创建「'+action.name+'」，可在宏库中编辑。')
      return true
    },name,choices,hint)
    name.oninput=update
    update()
    name.select()
  }
  return {configure,extract,exportBundle,references,exportPackage:packages.exportPackage}
}
