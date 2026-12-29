import {actionIssue} from './action.js'

export const layouts={buttons:'按钮',list:'列表',wheel:'轮盘'}

// Labels are for display only. Keep selections bound to the original ID.
export function macroLabels(items,location){
  const labels=new Map(),seen=new Set(),repeated=new Set()
  for(const item of items){
    if(item.kind!=='macro')continue
    const label=location(item)
    if(seen.has(label))repeated.add(label)
    seen.add(label)
    labels.set(item.id,label)
  }
  for(const [id,label] of labels)if(repeated.has(label))labels.set(id,label+' · '+id)
  return labels
}

export function launcherKey({id,presetId,preset}){
  return JSON.stringify([id,presetId,presetId===undefined?preset:null])
}

// Project onto the allowlist on both read and write. Never cache arguments,
// macro contents or permissions, even when a preference contains extra fields.
export function launcherConfig(data){
  const layout=typeof data?.layout==='string'&&Object.hasOwn(layouts,data.layout)?data.layout:'buttons'
  const entries=[],seen=new Set()
  for(const row of Array.isArray(data?.entries)?data.entries:[]){
    if(typeof row?.id!=='string'||!row.id.trim())continue
    if(row.preset!==undefined&&(typeof row.preset!=='string'||!row.preset.trim()))continue
    if(row.presetId!==undefined&&(typeof row.presetId!=='string'||!row.presetId.trim()))continue
    const {id,presetId,preset}=row,key=launcherKey(row)
    if(seen.has(key))continue
    seen.add(key)
    const entry={id}
    if(presetId!==undefined)entry.presetId=presetId
    if(preset!==undefined)entry.preset=preset
    entries.push(entry)
  }
  return {layout,entries}
}

export function boundPreset(item,presetId){
  if(item?.kind==='macro'&&presetId!==undefined)
    return item.action?.presets?.find(p=>p.id===presetId)
}

export function resolveLauncher(entry,byId){
  const item=byId.get(entry.id)
  const label=entry.preset??entry.presetId
  if(item?.kind!=='macro')return {error:'宏已移除',preset:label}
  if(label===undefined)return {item,prompt:!!item.action?.inputs?.length}
  if(entry.presetId===undefined)return {item,error:'预设需重新绑定',preset:label}
  const preset=boundPreset(item,entry.presetId)
  if(!preset)return {item,error:'预设已移除',preset:label}
  return {item,preset:preset.name,args:preset.args,prompt:!!actionIssue(item.action,preset.args)}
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
