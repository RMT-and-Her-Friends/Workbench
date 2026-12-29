import {h} from '../../sdk/core.js'
import {request} from './bridge.js'
import {confirmAction,detail,notify} from '../../sdk/workspace.js'
import {dialog,button,stepTitle} from './steps.js'
import {callerIndex,stepChanges} from './version-diff.js'

const labels={auto:'自动保存前',delete:'删除前',bulk:'批量变更前',restore:'恢复前',draft:'冲突草稿'}
const title=v=>new Date(v.time).toLocaleString()+' · '+labels[v.reason]
const indexOf=items=>new Map(items?.map(i=>[i.id,i]))
const enabled=item=>item.kind==='macro'?item.triggers?.filter(t=>t.enabled).length||0:0
const names=items=>items.slice(0,3).map(i=>'「'+String(i.name??i).slice(0,24)+'」').join('、')+(items.length>3?'等 '+items.length+' 项':'')
function path(item,index){
  const parts=[item.name]
  for(let p=index.get(item.parent);p;p=index.get(p.parent))parts.unshift(p.name)
  return parts.join(' / ')
}

// Object keys may arrive in a different order after a save.
function same(a,b){
  if(a===b)return true
  if(!a||!b||typeof a!=='object'||typeof b!=='object'||Array.isArray(a)!==Array.isArray(b))return false
  const keys=Object.keys(a)
  return keys.length===Object.keys(b).length&&keys.every(k=>Object.hasOwn(b,k)&&same(a[k],b[k]))
}
function changes(now,then){
  const fields={name:'名称',steps:'步骤',action:'动作定义',triggers:'触发器',maxRunSeconds:'运行时限'}
  const changed=new Set()
  for(const k of new Set([...Object.keys(now),...Object.keys(then)])){
    if(k==='parent')continue
    // Restoration always disables historical rules, even if the snapshot
    // itself still has them enabled. Compare the resulting state.
    const next=k==='triggers'?then.triggers?.map(t=>({...t,enabled:false})):then[k]
    if(!same(now[k],next))changed.add(Object.hasOwn(fields,k)?fields[k]:'其他设置')
  }
  return [...changed].join('、')
}

const fieldNames=new Map(Object.entries({
  args:'参数',kind:'步骤类型',value:'值',note:'备注',name:'变量名',saveAs:'结果保存到',
  disabled:'已禁用',breakpoint:'断点',macroId:'目标宏 ID',probe:'检测动作',title:'标题',
  definition:'工具定义',rawName:'工具名',op:'操作',scope:'范围',branches:'分支',
}))
function display(value,hidden){
  if(value===undefined)return '（未设置）'
  if(hidden)return '••••••'
  if(typeof value==='string')return value===''?'（空文本）':'“'+value+'”'
  return JSON.stringify(value)
}
function fieldRow({path,before,after,masked}){
  const [key,...rest]=path
  const name=[fieldNames.get(key)??key,...rest].join(' › ')
  const label=h('div','',name),left=h('div'),right=h('div')
  function render(){
    left.textContent=display(before,masked)
    right.textContent=display(after,masked)
  }
  if(masked){
    const toggle=button('macro-version-reveal','显示',()=>{
      masked=!masked
      toggle.textContent=masked?'显示':'遮盖'
      toggle.ariaPressed=String(!masked)
      render()
    })
    toggle.ariaLabel='切换显示「'+name+'」的前后值'
    toggle.ariaPressed='false'
    label.append(toggle)
  }
  render()
  return h('div','mv-field',label,left,right)
}
// Restoring a deleted macro can add thousands of steps or array elements.
function appendRows(container,items,render){
  let start=0
  function next(){
    const end=Math.min(start+50,items.length)
    for(;start<end;start++)container.append(render(items[start]))
    if(start<items.length){
      const more=button('macro-version-more','显示更多（剩余 '+(items.length-start)+' 项）',()=>{
        more.remove()
        next()
      })
      container.append(more)
    }
  }
  next()
}
function stepRow({from,to,moved,fields}){
  const {node,order}=to??from
  const action=!from?'新增':!to?'删除':moved?'移动':'修改'
  const number=from&&to&&from.order!==to.order?from.order+' → '+to.order:order
  const title=node.kind==='comment'?'注释行':node.kind==='group'?'分组':node.kind==='inline'?'展开的步骤':
    node.kind==='variable'?'变量操作 · '+node.name:stepTitle(node)
  const row=h('div','mv-step',h('strong','',action+' · 第 '+number+' 步 · '+title))
  if(fields.length)row.append(h('div','mv-field mv-head',h('div','','字段'),h('div','','当前'),h('div','','恢复后')))
  appendRows(row,fields,fieldRow)
  return row
}

// Existing secondary items only have their triggers paused. They retain
// their editor objects and do not count as definition replacements.
export function restoredItems({item,also,unchanged},existing){
  const added=also.filter(i=>!existing.has(i.id))
  return unchanged?added:[item,...added]
}
export function showVersions(library,revision,restore,restoreImpact=()=>[]){
  const panel=h('div','mc-versions')
  const d=dialog('历史版本与回收站',panel)
  d.addEventListener('close',()=>panel.replaceChildren(),{once:true})
  const current=()=>d.open&&panel.isConnected
  const existing=indexOf(library?.items)
  const callers=callerIndex(existing.values())
  let listing
  function confirm(params,message,label){
    d.close()
    confirmAction({title:label+'？',label,action:'macro-restore-ok',
      description:message+'恢复的触发器会停用。共享变量值不会回退。',accept:()=>restore(params)})
  }
  async function single(v,item,sharedMapping){
    const now=existing.get(item.id)
    const params={id:v.id,revision:listing.revision,item:item.id,replace:!!now,sharedMapping}
    panel.replaceChildren(h('p','','正在检查子宏和触发器…'))
    try{
      const {item:resolved,also,missing,reused,renamed,related,unresolved,sharedIds,sharedVersions,unchanged}=await request('macro.version',params)
      if(!current())return
      if(unresolved){
        panel.replaceChildren(h('p','','无法从历史版本确认以下共享变量的身份。请选择当前变量，或在名称可用时找回原定义。'))
        const fields=unresolved.map(name=>{
          const select=h('select')
          select.dataset.role='restore-binding'
          select.add(new Option('请选择…',''))
          if(!Object.hasOwn(sharedIds,name))select.add(new Option('找回原定义「'+name+'」','+'))
          for(const [label,id] of Object.entries(sharedIds))select.add(new Option('绑定到「'+label+'」',id))
          panel.append(h('label','ma-card','历史变量「'+name+'」',select))
          return [name,select]
        })
        panel.append(h('footer','',button('macro-version-back','返回版本内容',()=>preview(v)),
          button('restore-resolve','核对恢复范围',()=>{
            for(const [,field] of fields)if(!field.value)return field.focus()
            single(v,item,Object.fromEntries(fields.map(([name,field])=>[name,field.value==='+'?'':field.value])))
          })))
        return
      }
      const added=also.filter(i=>!existing.has(i.id)),paused=also.filter(i=>existing.has(i.id))
      params.sharedVersions=sharedVersions
      const fields=now&&changes(now,resolved)
      let text=now?'将「'+now.name+'」回退到 '+title(v)+(fields?'，覆盖'+fields:'，按当前绑定解析后内容相同')+'，保留当前文件夹。':
        '按原标识找回「'+item.name+'」。原文件夹已删除时放到根目录。'
      for(const [old,name] of Object.entries(renamed))
        text+='共享变量「'+old+'」将'+(Object.hasOwn(sharedMapping??{},old)?'重新绑定到':'沿用现名')+'「'+name+'」。'
      for(const [name,id] of Object.entries(sharedMapping??{}))if(!id)text+='找回共享变量「'+name+'」的原定义。'
      if(related.length)text+='可能读到新值的宏及其调用方有'+names(related.map(id=>existing.get(id)))+'。'
      const lost=restoreImpact(library.items,restoredItems({item:resolved,also,unchanged},existing))
      if(lost.length)text+='将清除'+names(lost)+'受影响的撤销、重做或展开还原记录。'
      if(added.length)text+='同时找回缺失的子宏'+names(added)+'。'
      if(reused.length)text+='沿用现有子宏'+names(reused.map(id=>existing.get(id)))+'。'
      if(missing.length)text+='仍缺少子宏 '+names(missing)+'，运行前请修复调用。'
      const affected=callers([item.id,...added.map(i=>i.id)]).map(c=>c.owner)
      if(item.kind==='macro'&&affected.length)text+='受影响的调用方有'+names(affected)+'。'
      if(paused.length)text+='为避免自动运行，将停用调用方'+names(paused)+'的触发器。'
      if(item.kind==='macro')text+='已有调用将指向恢复后的宏，请核对参数。'
      confirm(params,text,now?'回退这个宏':'恢复项目')
    }catch(e){
      if(current())panel.replaceChildren(h('p','',detail(e)),button('macro-version-back','返回版本内容',()=>preview(v)))
    }
  }
  async function preview(v){
    panel.replaceChildren(h('p','','正在读取历史版本…'))
    try{
      const {items}=await request('macro.version',{id:v.id})
      if(!current())return
      const index=indexOf(items)
      const rows=h('div','mc-choices')
      const missing=items.filter(i=>!existing.has(i.id))
      const present=items.filter(i=>existing.has(i.id))
      const removed=library?.items.filter(i=>!index.has(i.id))??[]
      const unchanged=[]
      let firstEdit,firstDetails
      function append(summary,now,item,action){
        const row=h('section','mv-item',h('div','mv-item-head',h('span','',summary),action))
        rows.append(row)
        if(now?.kind!=='macro'&&item?.kind!=='macro')return
        const id=(item??now).id
        const content=h('div','mv-content')
        const details=h('details','',h('summary','','步骤差异与当前调用方'),content)
        details.dataset.item=id
        row.append(details)
        firstDetails??=details
        if(now&&item&&!same(now.steps,item.steps))firstEdit??=details
        details.ontoggle=()=>{
          content.replaceChildren()
          if(!details.open)return
          const links=callers([id])
          if(library){
            const list=h('div','mv-callers',links.length?'当前调用方 · '+links.length+' 个':'当前没有启用的调用步骤')
            for(const {owner,order,target} of links){
              const route=target===id?'直接调用':'经「'+existing.get(target).name+'」间接调用'
              list.append(h('div','',path(owner,existing)+' · '+owner.id+' · 第 '+order+' 步 · '+route+
                (enabled(owner)?' · 有已启用的触发器':'')))
            }
            content.append(list)
          }
          const diff=stepChanges(now?.steps,item?.steps)
          if(!diff.length)content.append(h('p','','没有步骤变化。'))
          appendRows(content,diff,stepRow)
        }
      }
      let changed=0
      for(const item of [...missing,...present]){
        const now=existing.get(item.id)
        const name=path(item,index)+(item.kind==='folder'?' · 文件夹':' · '+item.steps.length+' 步')
        const fields=now&&changes(now,item)
        const moved=now&&(now.parent??null)!==(item.parent??null)
        if(now&&(fields||moved))changed++
        const diff=now?[fields,moved?'位置':''].filter(Boolean).join('、'):''
        const before=now&&(moved||now.name!==item.name)?path(now,existing)+' → ':''
        const summary=before+name+(diff?'（'+diff+'）':'')+(now&&enabled(now)?' · 停用触发器':'')
        if(library&&(!now||fields&&now.kind==='macro'&&item.kind==='macro')){
          const b=button(now?'macro-rollback-item':'macro-recover-item',
            now?'回退…':'找回…',()=>single(v,item),'undo')
          b.dataset.item=item.id
          b.ariaLabel=(now?'回退 · ':'找回 · ')+summary
          append(summary,now,item,b)
        }else if(diff||!library)append(summary,now,item)
        else unchanged.push(name)
      }
      for(const item of removed)append('整库恢复将移除 · '+path(item,existing),item)
      const initial=firstEdit??firstDetails
      if(initial)initial.open=true
      for(const name of unchanged)rows.append(h('p','','不变 · '+name))
      const impact='整库恢复将找回 '+missing.length+' 项，修改 '+changed+' 项，移除 '+removed.length+' 项。'
      const confirmAll=()=>confirm({id:v.id,revision:listing.revision},
        '整个宏库将替换为 '+title(v)+' 的版本。'+(library?impact+
          (removed.length?'将移除'+names(removed)+'。':'')+(revision?'当前版本会先备份。':''):'损坏的原文件将单独保留。'),'恢复整个宏库')
      panel.replaceChildren(h('strong','',title(v)),
        h('p','','共 '+items.length+' 项。'+(library?impact:'宏库未能打开，可从此版本恢复。')),
        rows,h('footer','',button('macro-version-back','返回版本列表',list),button('macro-recover-all','恢复整个宏库…',confirmAll,'refresh')))
    }catch(e){
      if(current())panel.replaceChildren(h('p','',detail(e)),button('macro-version-back','返回版本列表',list))
    }
  }
  function list(){
    const rows=h('div','mc-choices')
    for(const v of listing.versions){
      const b=button('macro-version',h('span','',title(v)),()=>preview(v),'clock')
      b.dataset.reason=v.reason
      rows.append(b)
    }
    panel.replaceChildren(h('p','',rows.children.length?'选择版本查看差异、找回已删除项目、回退单个宏或恢复整个宏库。最多保留 20 份，较大的宏库会保留更少。':'暂无可恢复的版本。删除、批量变更或恢复前会保存当前宏库。'),rows)
  }
  request('macro.versions').then(data=>{
    if(!current())return
    if(library&&data.revision!==revision){
      d.close()
      return notify('磁盘上的宏库已变更，请先核对后再恢复。')
    }
    listing=data
    list()
  }).catch(e=>{if(current())panel.replaceChildren(h('p','',detail(e)))})
}
