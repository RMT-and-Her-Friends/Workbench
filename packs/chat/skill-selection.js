// Only the picker groups skill preferences alongside tool checkboxes. A
// preference is not a tool name, a command, or a grant for another turn.
const prefix='@skill/'
export const autoOption=guide=>prefix+guide.context
export const isAuto=name=>name.startsWith(prefix)

export function catalogSkills(manual,automatic) {
  return {
    byId:new Map(manual.map(guide=>[guide.id,guide])),
    automatic:new Map(automatic.map(guide=>[autoOption(guide),guide]))
  }
}

export function checkSelection(picked,index,mode) {
  const now=index.byId.get(picked.id)
  if(!now)return index.byId.size && [...index.byId.values()].some(row=>row.command===picked.command)
    ? '来源已改变，请重新选择' : '来源不可用，请重新选择'
  if(now.revision!==picked.revision)return '内容或资料已变更 '+(picked.version||picked.revision.slice(0,8))+' → '+(now.version||now.revision.slice(0,8))
  if(now.missing.length)return '缺少'+now.missing.join('、')
  if(!now.modes.includes(mode))return mode==='manual'?'无法手选此技能':'无法自动使用此技能'
  if(now.context!==picked.context)return '提供方、依赖或使用范围已改变，请重新选择'
  if(mode==='automatic'&&!index.automatic.has(autoOption(now)))return '无法自动发现此技能'
  return ''
}

export function selectForTurn(kind,names,manual,index) {
  if(kind==='summary')return {tools:[]}
  const tools=names.filter(name=>!isAuto(name))
  if(kind!=='ask')return {tools}
  const chosen=new Map()
  function include(guide,mode) {
    if(!guide)throw Error('技能已变化，请重新选择。')
    const problem=checkSelection(guide,index,mode)
    if(problem)throw Error(guide.command+' · '+problem)
    const {id,revision,context}=guide
    if(!chosen.has(id))chosen.set(id,{id,revision,context,mode,resources:[]})
  }
  for(const guide of manual)include(guide,'manual')
  for(const name of names)if(isAuto(name))include(index.automatic.get(name),'automatic')
  if(chosen.size>8)throw Error('每次发送最多使用 8 份技能，请减少所选技能。')
  return chosen.size?{tools,skills:[...chosen.values()]}:{tools}
}
