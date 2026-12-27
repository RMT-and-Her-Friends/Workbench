import {h} from '../dom.js'
import {request} from '../protocol.js'
import {confirmAction,detail,notify} from '../ai/controls.js'
import {dialog,button} from './steps.js'

const labels={auto:'自动保存前',delete:'删除前',bulk:'批量变更前',restore:'恢复前'}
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

export function showVersions(library,revision,restore){
  const panel=h('div','mc-versions')
  const d=dialog('历史版本与回收站',panel)
  const current=()=>d.open&&panel.isConnected
  const existing=indexOf(library?.items)
  let listing
  function confirm(params,message,label){
    d.close()
    confirmAction({title:label+'？',label,action:'macro-restore-ok',
      description:message+'恢复的触发器会停用。共享变量值不会回退。',accept:()=>restore(params)})
  }
  async function single(v,item){
    const now=existing.get(item.id)
    const params={id:v.id,revision:listing.revision,item:item.id,replace:!!now}
    panel.replaceChildren(h('p','','正在检查子宏和触发器…'))
    try{
      const {also,missing,reused}=await request('macro.version',params)
      if(!current())return
      const added=also.filter(i=>!existing.has(i.id)),paused=also.filter(i=>existing.has(i.id))
      let text=now?'将「'+now.name+'」回退到 '+title(v)+'，覆盖'+changes(now,item)+'，保留当前文件夹。':
        '按原标识找回「'+item.name+'」。原文件夹已删除时放到根目录。'
      if(added.length)text+='同时找回缺失的子宏'+names(added)+'。'
      if(reused.length)text+='沿用现有子宏'+names(reused.map(id=>existing.get(id)))+'。'
      if(missing.length)text+='仍缺少子宏 '+names(missing)+'，运行前请修复调用。'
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
            h('span','',(now?'回退 · ':'找回 · ')+summary),()=>single(v,item),'undo')
          b.dataset.item=item.id
          rows.append(b)
        }else if(diff||!library)rows.append(h('p','',summary))
        else unchanged.push(name)
      }
      for(const item of removed)rows.append(h('p','','整库恢复将移除 · '+path(item,existing)))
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
