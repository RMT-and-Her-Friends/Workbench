import {replacedText} from './replace-fields.js'

// Keep just the selected fields in history. Step IDs are unique within one
// macro only, and a normal edit followed by undo can recreate nested objects.
export function replacementChange(selections,replacement){
  const patches=[],owners=new Set()
  let count=0
  for(const {row,matches} of selections){
    if(!matches.length)continue
    const {item,node,path,before}=row
    const after=replacedText(row,replacement,matches)
    if(before===after)continue
    let current=item,depth=0
    while(current!==node&&depth<path.length&&current)current=current[path[depth++]]
    if(current!==node)throw new Error('步骤已变化，请重新预览。')
    const clear=depth===path.length-1&&path.at(-1)==='note'&&node.kind!=='comment'&&!after.trim()
    patches.push({item,stepId:node.id,depth,path,before,after:clear?undefined:after})
    owners.add(item)
    count+=matches.length
  }
  if(!patches.length)throw new Error('没有需要更改的内容。')
  return {type:'replace',owners:[...owners],patches,count}
}

export function prepareReplacement(library,change,direction,issue){
  const draft=structuredClone(library)
  const copies=new Map(library.items.map((item,i)=>[item,draft.items[i]]))
  const updates=[],affected=new Map()
  const stale=()=>{throw new Error('步骤内容已变化，未执行替换。请重新核对。')}
  for(const {item,stepId,depth,path,before,after} of change.patches){
    let obj=item,copy=copies.get(item)
    if(!copy)stale()
    for(const [i,key] of path.slice(0,-1).entries()){
      if(!obj||!Object.hasOwn(obj,key))stale()
      obj=obj[key]
      copy=copy[key]
      if(i+1===depth){
        if(obj?.id!==stepId)stale()
        affected.set(obj,{copy,item})
      }
    }
    const field=path.at(-1)
    const [expected,value]=direction==='undo'?[after,before]:[before,after]
    if(!obj||(Object.hasOwn(obj,field)?obj[field]:undefined)!==expected)stale()
    function write(target){
      if(value===undefined)delete target[field]
      else target[field]=value
    }
    write(copy)
    updates.push(()=>write(obj))
  }
  // Check the combined result, e.g. deleting both a control's name and ID.
  // Existing drafts and history restoration must remain editable.
  if(!direction&&issue){
    const targets=new Map(library.items.filter(m=>m.kind==='macro').map(m=>[m.id,m.name]))
    for(const [step,{copy,item}] of affected){
      const error=issue(copy,targets)
      if(error&&error!==issue(step,targets))throw new Error('「'+item.name+'」'+error)
    }
  }
  return {draft,apply(){for(const update of updates)update()}}
}
