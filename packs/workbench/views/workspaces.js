import {h} from '../../../sdk/platform/dom.js'

export function workspaceDeck(){
  const items=new Map()
  let nav,active,chosen=false
  function select(name,user=true){
    if(user)chosen=true
    active=name
    for(const [key,item] of items){
      item.frame.hidden=key!==name
      item.button.ariaPressed=String(key===name)
    }
    if(nav)nav.firstChild.ariaPressed=String(!name)
    document.body.classList.toggle('workspace-active',!!name)
    if(user&&name){
      const frame=items.get(name)?.frame
      // The iframe element observes modal and inert state in the shell.
      frame?.focus()
    }
  }
  const home=()=>select(null)
  function mountWorkspace({name,title,order,frame,own}){
    if(!nav){
      nav=h('div','workspace-tabs')
      const back=h('button','','工作台')
      back.onclick=home
      nav.append(back)
      document.querySelector('header .drag').before(nav)
    }
    const button=h('button','',title)
    button.dataset.workspace=name
    button.onclick=()=>select(name)
    frame.className='workspace-frame'
    frame.dataset.workspace=name
    items.set(name,{button,frame,order})
    const ordered=[...items.entries()].sort((a,b)=>a[1].order-b[1].order)
    for(const [,entry] of ordered)nav.append(entry.button)
    document.body.append(frame)
    select(chosen?active:ordered[0][0],false)
    own(()=>{
      items.delete(name)
      button.remove()
      if(active===name){chosen=false;select(items.keys().next().value,false)}
      if(!items.size){nav.remove();nav=null;chosen=false}
    })
    return ()=>select(name)
  }
  return {mountWorkspace,openManager(){home();document.querySelector('[data-role=updates]').click()}}
}
