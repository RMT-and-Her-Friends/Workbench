import {branches,branchPrefix,walkSteps} from './step-links.js'

// Use the editor's numbering and stable step IDs. Exclude child lists from
// each step's own fields so edits inside a branch are reported just once.
function indexSteps(steps){
  const index=new Map()
  function visit(list,prefix='',parent='',branch=''){
    list.forEach((node,i)=>{
      const order=prefix+(i+1)
      const children=branches(node)
      const fields={...node}
      delete fields.id
      if(node.kind==='flow')fields.branches=Object.keys(children).sort()
      else for(const key of Object.keys(children))delete fields[key]
      index.set(node.id,{node,order,parent,branch,fields})
      Object.entries(children).forEach(([key,nodes],j)=>visit(nodes,branchPrefix(order,j),node.id,key))
    })
  }
  visit(steps)
  return index
}

const sameList=(a,b)=>a.parent===b?.parent&&a.branch===b?.branch
function rankCommon(index,other){
  const counts=new Map()
  for(const [id,entry] of index){
    if(!sameList(entry,other.get(id)))continue
    const group=entry.parent+':'+entry.branch
    entry.rank=counts.get(group)??0
    counts.set(group,entry.rank+1)
  }
}

const sensitive=/password|passwd|pwd|secret|token|api[-_ ]?key|access[-_ ]?key|private[-_ ]?key|authorization|cookie|credential|pin$|密码|密钥|令牌|口令|凭证|验证码/i
const location=/path[s]?$|dir(?:ectory)?$|folder$|^cwd$|路径|目录|文件夹/i
const meta=new Set(['kind','plugin','server','rawName','op','scope','mode','name','macroId','saveAs','itemAs'])
function hide(path,value,node){
  if(value==null)return false
  const variable=node?.kind==='variable'&&['value','expected'].includes(path[0])?node.name:''
  if(path.some(part=>sensitive.test(part))||sensitive.test(variable))return true
  if(typeof value==='object')return Object.keys(value).length>0
  if(typeof value!=='string'||!value)return false
  if(/:\/\/|[?#]|\bBearer\s|[\r\n]/i.test(value)||sensitive.test(value))return true
  if(path.length===1&&meta.has(path[0]))return false
  // Arbitrary text, including commands, annotations and unknown plugin
  // inputs, stays private. Show ordinary paths and named output variables.
  const key=path.findLast(k=>!/^\d+$/.test(k))
  if(location.test(key)||location.test(variable))return false
  return !(key==='value'||key==='output'||key==='destination')||!/^(?:[a-z]:[\\/]|\\\\|\.{0,2}\/)/i.test(value)
}

const object=v=>v!==null&&typeof v==='object'
const own=(v,k)=>v!=null&&Object.hasOwn(v,k)?v[k]:undefined
function compare(before,after,path,from,to,rows){
  if(before===after)return
  if(object(before)&&after===undefined||object(after)&&before===undefined||
    object(before)&&object(after)&&Array.isArray(before)===Array.isArray(after)){
    const keys=new Set([...Object.keys(before??{}),...Object.keys(after??{})])
    for(const k of keys)compare(own(before,k),own(after,k),[...path,k],from,to,rows)
    if(keys.size||before!==undefined&&after!==undefined)return
  }
  rows.push({path,before,after,masked:hide(path,before,from)||hide(path,after,to)})
}

export function stepChanges(current=[],restored=[]){
  const before=indexSteps(current),after=indexSteps(restored),changes=[]
  rankCommon(before,after)
  rankCommon(after,before)
  for(const id of new Set([...after.keys(),...before.keys()])){
    const from=before.get(id),to=after.get(id),fields=[]
    const moved=!!(from&&to&&(!sameList(from,to)||from.rank!==to.rank))
    compare(from?.fields,to?.fields,[],from?.node,to?.node,fields)
    if(moved||fields.length)changes.push({id,from,to,moved,fields})
  }
  return changes
}

// Match the host's executable edges. Inline source IDs are not calls.
export function callerIndex(items){
  const parents=new Map()
  for(const owner of items)if(owner.kind==='macro')walkSteps(owner.steps,(node,order,disabled)=>{
    if(disabled||node.kind!=='call')return
    if(!parents.has(node.macroId))parents.set(node.macroId,[])
    parents.get(node.macroId).push({owner,order})
  })
  return ids=>{
    const pending=new Set(ids),callers=[]
    for(const target of pending)for(const {owner,order} of parents.get(target)??[]){
      if(pending.has(owner.id))continue
      pending.add(owner.id)
      callers.push({owner,order,target})
    }
    return callers
  }
}
