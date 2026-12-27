import {actionIssue} from './action.js'

export const layouts={buttons:'按钮',list:'列表',wheel:'轮盘'}

// Project onto the allowlist on both read and write. Never cache arguments,
// macro contents or permissions, even when a preference contains extra fields.
export function launcherConfig(data){
  const layout=typeof data?.layout==='string'&&Object.hasOwn(layouts,data.layout)?data.layout:'buttons'
  const entries=[],seen=new Set()
  for(const row of Array.isArray(data?.entries)?data.entries:[]){
    if(typeof row?.id!=='string'||!row.id.trim())continue
    if(row.preset!==undefined&&(typeof row.preset!=='string'||!row.preset.trim()))continue
    const {id,preset}=row,key=JSON.stringify([id,preset])
    if(seen.has(key))continue
    seen.add(key)
    entries.push(preset===undefined?{id}:{id,preset})
  }
  return {layout,entries}
}

export function resolveLauncher(entry,byId){
  const item=byId.get(entry.id)
  if(item?.kind!=='macro')return {error:'宏已移除'}
  if(entry.preset===undefined)return {item,prompt:!!item.action?.inputs?.length}
  const preset=item.action?.presets?.find(p=>p.name===entry.preset)
  if(!preset)return {item,error:'预设已移除'}
  return {item,args:preset.args,prompt:!!actionIssue(item.action,preset.args)}
}

export function launcherState(job){
  if(!job)return 'idle'
  if(job.state)return job.state
  if(job.stopping)return 'stopping'
  if(job.approval)return 'approval'
  if(job.repair)return 'repair'
  if(job.checking)return 'checking'
  if(job.debug?.state==='paused')return 'paused'
  return job.pauseState||'running'
}

export const wheelSize=6
export function wheelPosition(index,count){
  const angle=2*Math.PI*index/count
  return {left:(50+35*Math.sin(angle))+'%',top:(50-36*Math.cos(angle))+'%'}
}
