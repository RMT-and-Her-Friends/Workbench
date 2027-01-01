import {createHash} from 'node:crypto'
import {matches} from './contracts.mjs'
import {idPattern,versionPattern} from './inspect.mjs'

export const sha256=data=>createHash('sha256').update(data).digest('hex')
export function failedInput(files){
  if(!files)return
  const report={}
  try{
    const doc=JSON.parse(new TextDecoder().decode(files.get('plugin.json')))
    if(typeof doc.name==='string'&&idPattern.test(doc.name))report.name=doc.name
    if(typeof doc.version==='string'&&versionPattern.test(doc.version))report.version=doc.version
  }catch{ /* Invalid manifests still have a digest. */ }
  return {...identity({report,files}),partial:true}
}

export function identity({report,files}){
  const entries=[...files].map(([name,data])=>[name,sha256(data)]).sort(([a],[b])=>a<b?-1:a>b?1:0)
  return {name:report.name,version:report.version,revision:sha256(JSON.stringify(entries))}
}

// This catalog describes the explicitly supplied manifests under the trial
// policy. It never resolves a service binding or probes another installation.
const grants=new Set(['workspace','storage','tasks.summary'])
export function catalog(inputs){
  const plugins=inputs.map(input=>{
    const {report:r,uiOnly,files}=input
    const ext=JSON.parse(new TextDecoder().decode(files.get('plugin.json'))).extensions['local.rmt.workbench']
    const permissions=(r.permissions??[]).map(id=>({id,status:grants.has(id)?'available':'unauthorized'}))
    const allowed=uiOnly&&!r.contracts.needs.some(n=>Object.hasOwn(r.requiresServices??{},n.id))&&
      !ext.contributes&&!ext.frontend.window&&!ext.requires?.runtime&&
      permissions.every(p=>p.status==='available')
    const status=allowed?'available':'unauthorized'
    const denied=id=>({id,status:'unauthorized'})
    return {...identity(input),status,permissions,commands:r.commands,contracts:r.contracts,
      views:[...new Set([...(r.views??[]),...Object.values(ext.views??{}).map(v=>v?.target)
        .filter(v=>typeof v==='string'&&/^[\w.-]+$/.test(v))])],menus:r.menus,workspace:!!r.workspace,
      services:Object.entries(r.services).flatMap(([kind,items])=>
        Object.entries(items??{}).map(([id,version])=>({id,version,kind,status}))),
      tools:r.tools.map(denied),macroActions:r.macroActions.map(denied),
      discovery:r.discovery?'unknown':undefined}
  })
  if(new Set(plugins.map(p=>p.name)).size!==plugins.length)throw Error('重复插件')
  for(const [i,plugin] of plugins.entries()){
    const {uses,requiresServices}=inputs[i].report
    plugin.dependencies=['uses','requiresServices'].flatMap(kind=>
      Object.entries(kind==='uses'?uses??{}:requiresServices??{}).map(([id,version])=>{
        const need=plugin.contracts.needs.find(n=>n.id===id)
        if(need){
          const candidates=plugins.filter(p=>p.contracts.provides.some(s=>matches(s,need))).map(p=>p.name)
          return {kind,id,version,candidates,status:candidates.length?'unauthorized':'missing',binding:'unknown'}
        }
        const candidates=plugins.flatMap(p=>p.services.filter(s=>s.id===id&&s.version===version&&
          !(s.kind==='runtime'&&p.contracts.provides.some(c=>c.id===id))))
        const status=!candidates.length?'missing':
          plugin.status==='unauthorized'||!candidates.some(s=>s.status==='available')?'unauthorized':'unbound'
        return {kind,id,version,status}
      }))
  }
  return {scope:'selected-manifests',plugins,
    access:{uiContent:'unauthorized',screenshot:'unauthorized',externalTransfer:'unauthorized'}}
}

export function outcome(result){
  if(result.stage==='受阻')return result.detail?.startsWith('加载超时')?
    {status:'unknown',phase:'load'}:{status:'blocked',phase:'load'}
  if(!['加载失败','激活失败','已激活'].includes(result.stage))throw Error('未知响应')
  const plugins=(result.plugins??[]).map(({name,version,loaded,stage,subscriptions})=>({
    name,version,loaded,activated:stage==='已激活',subscriptions
  }))
  const evidence={session:result.session,plugins,visible:result.visible,mounts:result.mounts}
  if(result.stage!=='已激活')return {...evidence,status:'blocked',phase:result.stage==='加载失败'?'load':'activate'}
  if(!plugins.length||plugins.some(p=>!p.loaded||!p.activated))throw Error('缺少激活记录')
  const calls=plugins.filter(p=>p.subscriptions>0).map(p=>({plugin:p.name,method:'tasks.subscribe',status:'succeeded'}))
  return {...evidence,status:'activated',phase:'activate',calls}
}
