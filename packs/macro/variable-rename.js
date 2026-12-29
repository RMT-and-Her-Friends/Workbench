import {variableLinks,renameVariable} from './variable-links.js'

// Validate and write a detached copy first. Keep the live step objects so
// history, folded groups and editor bookmarks continue to use their identities.
export function prepareRename(library,actor,change,direction){
  const reverse=direction==='undo'
  const from=reverse?change.to:change.from,to=reverse?change.from:change.to
  const key=reverse?change.nextKey:change.key
  if(!to||to!==to.trim()||/[.\p{Cc}]/u.test(to))throw new Error('请输入有效变量名，不能包含点号、控制字符或首尾空格。')
  if(from===to)throw new Error('请填写不同的新名称。')
  const draft=structuredClone(library)
  const shared=change.scope==='shared'
  const items=shared?draft.items:draft.items.filter(item=>item.id===actor.id)
  let nextKey
  if(key)nextKey=renameVariable(items,{key},to,{restore:reverse})
  else{
    // A session value may exist even when no macro refers to it.
    if(!shared||variableLinks(items).some(v=>v.scope==='shared'&&(v.name===from||v.name===to)))
      throw new Error('共享变量已有引用或名称冲突，请重新选择。')
  }

  const patches=[],owners=new Set([actor])
  function compare(live,copy,path){
    for(const k of Object.keys(copy)){
      if(copy[k]===live[k])continue
      if(copy[k]&&typeof copy[k]==='object')compare(live[k],copy[k],[...path,k])
      else patches.push({obj:live,key:k,value:copy[k],path:[...path,k]})
    }
  }
  for(const [i,owner] of library.items.entries()){
    if(owner.kind!=='macro'||!shared&&owner!==actor)continue
    const before=patches.length
    compare(owner,draft.items[i],[owner.id])
    if(patches.length!==before)owners.add(owner)
  }
  // A newly added caller or a changed custom action output must not join a
  // previous rename just because someone later undoes it in a different macro.
  const locations=patches.map(p=>JSON.stringify(p.path)).sort().join('\n')
  if(direction){
    if(locations!==change.locations||nextKey!==(reverse?change.key:change.nextKey))
      throw new Error('变量引用已变化，无法恢复这次重命名。')
  }else Object.assign(change,{owners:[...owners],nextKey,locations})
  const renameShared=shared?{from,to,expectedVersion:change.token.version}:undefined
  return {draft,renameShared,apply(){
    for(const patch of patches)patch.obj[patch.key]=patch.value
  }}
}
