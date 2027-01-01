import {h} from '../../../sdk/platform/dom.js'

export const pendingUpdates=items=>items.filter(item=>item.installed&&item.available&&!item.problem)

// A line may occur in several contributions. Match each occurrence once.
export function difference(before,after){
  const counts=new Map()
  for(const line of before)counts.set(line,(counts.get(line)??0)+1)
  return after.filter(line=>{
    if(!counts.get(line))return true
    counts.set(line,counts.get(line)-1)
    return false
  })
}

export function updateDiff(info,from,to){
  const {previousDisclosures:before,disclosures:after}=info
  const view=h('section','update-impact',h('strong','','更新差异 · '+info.name),
    h('div','','当前 · ',h('bdi','',from),' · '+info.installedVersion),
    h('code','update-hash','安装修订 · '+info.installedStamp),
    h('div','','新版 · ',h('bdi','',to),' · '+info.version),
    h('code','update-hash','包 SHA-256 · '+info.sha256))
  view.dataset.role='updates-diff'
  if(!Array.isArray(before)||!Array.isArray(after)){
    view.append(h('div','update-warning','无法比对旧版声明，请核对新版的依赖和权限。'))
    return view
  }
  const removed=difference(after,before),added=difference(before,after)
  if(!removed.length&&!added.length)view.append(h('div','','依赖、权限和运行方式等声明未变。'))
  for(const line of removed)view.append(h('div','','原声明 − ',h('bdi','',line)))
  for(const line of added)view.append(h('div','update-warning','新声明 + ',h('bdi','',line)))
  return view
}

// Compare the reviewed ZIP and the installed revision both before disabling
// and before publishing. Only the requested enabled -> disabled change is expected.
export function verifyUpdate(before,current,enabled){
  if(!before.installedStamp||!before.installedDigest||!before.sha256||
    current.enabled!==enabled||['name','installedStamp','installedDigest','sha256'].some(k=>before[k]!==current[k]))
    throw Error('插件修订、启用状态或更新包已变化，请重新核对。')
}

export async function stopTask(request,wait,taskId){
  if(wait.blocked||wait.phase!=='waiting'||!wait.affected.some(s=>s.tasks.some(t=>t.id===taskId)))return false
  const {active}=await request('tasks.snapshot',{})
  const task=active.find(t=>t.id===taskId)
  if(!task)return false
  const {id,source,revision}=task
  const reply=await request('tasks.control',{id,source,revision,action:'stop'})
  return reply.dispatched===true
}
