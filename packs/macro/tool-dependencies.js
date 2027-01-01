// Dependency traversal follows the editor's own step shapes.
export function branches(n){
  if(n.kind==='if')return {then:n.then,else:n.else}
  if(n.kind==='try')return {body:n.body,catch:n.catch,finally:n.finally}
  if(['inline','group','while'].includes(n.kind))return {body:n.body}
  return n.kind==='flow'?n.branches:{}
}

export function targetAction(n){
  const controls=n.locators.filter(l=>l.type==='control').length
  if(n.targetAction==='click')return 'click'
  if(n.targetAction!==undefined&&n.targetAction!=='invoke')return null
  if(controls&&controls===n.locators.length&&n.scope!=='desktop')return 'invoke'
  if(!controls&&n.targetAction===undefined)return 'click'
  return null
}

// Keep real bindings distinct from host-selected dependencies. Only real
// nodes can carry a saved definition or be rewritten during migration.
export function stepTools(n,visit,role='step',{dynamicWindows=true}={}){
  const builtin=(server,rawName)=>visit({plugin:'rmt-'+server,server,rawName},'implicit')
  function action(node,role){
    const window=node.args?.window_id
    // A variable may hold a plain id. Only saved selectors definitely need a lookup.
    if((window?.$window||dynamicWindows&&window?.$var)&&node.plugin==='rmt-'+node.server&&
        ['input','desktop','vision','ocr','uia'].includes(node.server))builtin('desktop','list_windows')
    visit(node,role)
  }
  if(n.kind==='tool'||n.kind==='flow')action(n,role)
  if(n.kind==='flow'&&n.probe)action(n.probe,'probe')
  if(n.kind!=='target')return
  if(n.scope==='window')builtin('desktop','list_windows')
  for(const locator of n.locators??[]){
    switch(locator.type){
      case 'plugin':visit(locator,'locator');break
      case 'control':
        builtin('uia','find_control')
        break
      case 'image':builtin('vision',locator.args?.scales===undefined?'find_image':'find_scaled_image');break
      case 'color':builtin('vision','find_color_pattern');break
      case 'text':builtin('ocr','find_text');break
    }
  }
  if(!n.locators?.length)return
  const mode=targetAction(n)
  // 未确认的历史链仍须完整展示原有依赖，避免导出或停用预览漏项。
  const legacy=!mode&&n.targetAction===undefined
  if(mode==='invoke'||legacy&&n.locators.some(l=>l.type==='control'))builtin('uia','invoke_control')
  if(mode==='click'||legacy&&n.locators.some(l=>l.type!=='control'))
    builtin('input',n.scope==='desktop'?'screen_mouse':'click_window')
}

// Tool policies follow enabled calls, including probes and nested actions.
// Visit each macro once even if the user is editing a circular call graph.
export function macroToolSteps(steps,items){
  const macros=new Map(items.filter(m=>m.kind==='macro').map(m=>[m.id,m.steps]))
  const pending=new Set([steps]),tools=[]
  function visit(nodes){
    for(const n of nodes){
      if(n.disabled)continue
      if(n.kind==='call'&&macros.has(n.macroId))pending.add(macros.get(n.macroId))
      // Probes precede branches. The flow controller follows its body.
      stepTools(n,tool=>{if(tool!==n||n.kind!=='flow')tools.push(tool)})
      Object.values(branches(n)).forEach(visit)
      if(n.kind==='flow')tools.push(n)
    }
  }
  for(const list of pending)visit(list)
  return tools
}
