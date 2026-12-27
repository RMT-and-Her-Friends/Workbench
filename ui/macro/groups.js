// Groups organize consecutive runs without reordering unselected steps or
// changing which branch runs them. All indices refer to the original lists.
export function groupSteps(rows,uuid){
  const groups=[]
  for(let end=rows.length;end>0;){
    const {list}=rows[end-1]
    let start=end-1
    while(start&&rows[start-1].list===list&&rows[start-1].index+1===rows[start].index)start--
    const group={id:uuid(),kind:'group',title:'分组',body:rows.slice(start,end).map(r=>r.node)}
    list.splice(rows[start].index,end-start,group)
    groups.push(group)
    end=start
  }
  return groups.reverse()
}

export function ungroupSteps(rows,uuid){
  const segments=[]
  for(const {node,list,index} of [...rows].reverse()){
    if(node.kind!=='group')continue
    const children=node.body.slice()
    if(node.disabled)for(const child of children)if(child.kind!=='comment')child.disabled=true
    if(node.note)children.unshift({kind:'comment',id:uuid(),note:node.note})
    list.splice(index,1,...children)
    segments.push(children)
  }
  return segments.reverse().flat()
}

// Folding is local to the editor. Revealing a breakpoint or log entry must
// never change the saved macro, its revision or the user's undo stack.
export function groupViews(){
  const folded=new WeakMap(),openers=new WeakMap()
  function bind(node,branch,toggle){
    function show(open){
      branch.hidden=!open
      toggle.ariaExpanded=String(open)
      toggle.title=open?'折叠分组':'展开分组'
      folded.set(node,!open)
    }
    show(!(folded.get(node)??node.collapsed))
    toggle.onclick=()=>show(branch.hidden)
    openers.set(branch,()=>show(true))
  }
  function expose(card){
    for(let el=card?.parentElement;el;el=el.parentElement){
      if(el.hidden)openers.get(el)?.()
    }
  }
  return {bind,expose}
}
