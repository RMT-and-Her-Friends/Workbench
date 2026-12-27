import {walkSteps} from './action-links.js'

// Index the step's own editable values, never its child steps, IDs or plugin
// definitions. A probe and alternate locators belong to the card that edits them.
function stepRows(steps,label){
  const rows=[]
  walkSteps(steps,(n,order,disabled)=>{
    const parts=[]
    function add(value){
      if(value===undefined)return
      if(value&&typeof value==='object')Object.values(value).forEach(add)
      else parts.push(String(value))
    }
    function parameters(node){
      if(node.args)add(Object.keys(node.args))
      for(const key of ['title','rawName','note','name','saveAs','itemAs','feedback','windowTitle',
        'left','right','extra','value','expected','taskId','timeoutMs','maxIterations','args','drafts','failure'])add(node[key])
    }
    add(label(n))
    const title=parts[0]||n.title||n.rawName||'步骤'
    parameters(n)
    if(n.probe)parameters(n.probe)
    if(n.kind==='target')for(const locator of n.locators)parameters(locator)
    const text=parts.join('\n')
    rows.push({id:n.id,order,disabled,title,text,key:text.toLowerCase()})
  })
  return rows
}

export function stepIndex(steps,label){
  const rows=stepRows(steps,label)
  return query=>{
    const term=query.trim().toLowerCase()
    return term?rows.filter(row=>row.key.includes(term)).map(row=>row.id):[]
  }
}

// Keep owners separate. Different macros may use the same step ID, and
// unrelated folders at different levels can have identical display names.
export function libraryIndex(items,label){
  const byId=new Map(items.map(item=>[item.id,item]))
  const groups=new Map(),targets=new Map()
  for(const item of items){
    if(item.kind!=='macro')continue
    const parent=item.parent??null
    if(!groups.has(parent)){
      const path=[]
      for(let f=byId.get(parent);f;f=byId.get(f.parent))path.unshift(f.name)
      groups.set(parent,{path,macros:[]})
    }
    const group=groups.get(parent)
    group.macros.push(item)
    targets.set(item.id,[...group.path,item.name].join(' / '))
  }
  const index=[...groups.values()]
  for(const group of index){
    group.macros=group.macros.map(({id,name,steps})=>({id,name,rows:stepRows(steps,n=>label(n,targets))}))
  }
  return query=>{
    const term=query.trim().toLowerCase()
    const results=[]
    if(!term)return results
    for(const group of index){
      const macros=[]
      for(const {id,name,rows} of group.macros){
        const hits=rows.filter(row=>row.key.includes(term))
        if(hits.length)macros.push({id,name,hits})
      }
      if(macros.length)results.push({path:group.path,macros})
    }
    return results
  }
}

export function stepFinder({role,host,expose,label,dismissOverlay,replace}){
  const field=role('step-find'),bar=field.closest('.mc-find'),count=role('step-find-count')
  const prev=role('step-find-prev'),next=role('step-find-next')
  let active,targets,search,prior,marked,hits=[],position=-1
  const controls=replace('step',field,()=>({ownerId:active?.id,stepId:hits[position]}))
  function paint(jump){
    if(marked)delete marked.dataset.findCurrent
    marked=null
    count.textContent=field.value.trim()?(position+1)+' / '+hits.length:''
    prev.disabled=next.disabled=!hits.length
    if(position<0)return
    marked=host.querySelector('[data-node-id="'+CSS.escape(hits[position])+'"]')
    if(!marked)return
    marked.dataset.findCurrent='true'
    if(jump){
      expose(marked)
      marked.querySelector('.mc-head').scrollIntoView({block:'center'})
    }
  }
  function update(jump){
    const id=hits[position]
    if(field.value.trim())search??=stepIndex(active.steps,n=>label(n,targets))
    hits=search?.(field.value)??[]
    position=hits.length?(jump?0:Math.max(0,hits.indexOf(id))):-1
    paint(jump)
  }
  function move(delta){
    if(!hits.length)return
    position=(position+delta+hits.length)%hits.length
    paint(true)
    field.focus()
  }
  function open(expand=false){
    dismissOverlay()
    if(!bar.contains(document.activeElement))prior=document.activeElement
    bar.hidden=false
    if(expand)controls.show()
    field.focus()
    field.select()
    paint(true)
  }
  function close(restore=false){
    if(bar.hidden)return
    if(bar.contains(document.activeElement)){
      document.activeElement.blur()
      if(restore)prior?.focus({preventScroll:true})
    }
    prior=search=undefined
    bar.hidden=true
    controls.reset()
    field.value=''
    update(false)
  }
  function refresh(){
    search=undefined
    if(!bar.hidden)update(false)
  }
  function bind(item,callTargets){
    if(active!==item)close()
    active=item
    targets=callTargets
    refresh()
  }
  function key(e,running){
    if(e.defaultPrevented||e.isComposing||e.target.closest?.('#journal,[role=dialog]'))return false
    const key=e.key.toLowerCase()
    if((e.ctrlKey||e.metaKey)&&!e.altKey&&!e.shiftKey&&(key==='f'||key==='h')){
      e.preventDefault()
      open(key==='h')
      return true
    }
    if(bar.hidden)return false
    if(e.key==='Escape'){
      if(running&&!bar.contains(e.target))return false
      e.preventDefault()
      close(true)
      return true
    }
    if(e.key==='Enter'&&bar.contains(e.target)&&(e.target===field||e.ctrlKey||e.metaKey)){
      e.preventDefault()
      move(e.shiftKey?-1:1)
      return true
    }
    return false
  }
  field.oninput=()=>update(true)
  prev.onclick=()=>move(-1)
  next.onclick=()=>move(1)
  role('step-find-close').onclick=()=>close(true)
  return {bind,key,open,close,refresh}
}
