import {h,icon} from '../dom.js'
import {side,openSide,dismissOverlay,selectPanel} from '../views/sidebars.js'
import {libraryIndex} from './step-find.js'

// Show just the matching line. A long argument should not bury the match
// outside the visible part of a narrow result.
function excerpt(text,term){
  const at=text.toLowerCase().indexOf(term)
  if(at<0)return h('span','',text)
  const line=text.lastIndexOf('\n',at-1)+1
  const start=Math.max(line,at-6)
  const end=at+term.length
  return h('span','',start>line?'…':'',text.slice(start,at),h('mark','',text.slice(at,end)),
    text.slice(end,end+60).split('\n')[0])
}

export function libraryFinder({role,items,label,reveal,clear,replace}){
  const field=role('library-find'),panel=field.closest('.side-catalog')
  const tab=role('library-find-tab'),results=role('library-results'),status=role('library-count')
  const heading=panel.querySelector('strong'),search=field.closest('.side-search')
  let references
  const selectedTab=()=>side.querySelector('.side-tabs [aria-pressed=true]')
  let previous=selectedTab(),index,timer,selected,jumping=false,restoreClosed=false
  const controls=replace('library',field,()=>selected?.dataset)
  const visible=()=>!side.hidden&&!panel.hidden
  function unmark(){
    clear()
    selected?.removeAttribute('aria-current')
    selected=null
  }
  function jump(button){
    if(timer){
      render()
      const {ownerId,stepId}=button.dataset
      button=results.querySelector('[data-owner-id="'+CSS.escape(ownerId)+'"][data-step-id="'+CSS.escape(stepId)+'"]')
    }
    if(!button)return
    const {ownerId,stepId}=button.dataset
    unmark()
    // Changing from chat or a folder to a macro selects the action palette.
    // Preserve the query, expanded results and scroll position across that switch.
    jumping=true
    try{
      if(!reveal(ownerId,stepId))return invalidate()
      selected=button
      selected.setAttribute('aria-current','true')
      if(panel.hidden)selectPanel(panel.id)
      if(dismissOverlay()){
        index=selected=undefined
        results.replaceChildren()
      }else button.scrollIntoView({block:'nearest'})
    }finally{jumping=false}
  }
  function result(owner,row,term){
    const title=row.usage?h('span','',row.title):excerpt(row.title,term)
    const text=h('span','ml-hit-text',title)
    if(row.usage)text.append(h('span','',row.usage))
    else if(!row.title.toLowerCase().includes(term))text.append(excerpt(row.text,term))
    const button=h('button','ml-hit',h('small','',row.order),text)
    if(row.disabled)button.append(h('small','','已禁用'))
    Object.assign(button.dataset,{role:'library-hit',ownerId:owner.id,stepId:row.id})
    button.onclick=()=>jump(button)
    button.title=row.order+' · '+row.title
    return button
  }
  function render(){
    clearTimeout(timer)
    timer=undefined
    unmark()
    results.replaceChildren()
    results.scrollTop=0
    status.textContent=''
    const term=field.value.trim().toLowerCase()
    if(!references&&!term){
      index=undefined
      results.append(h('p','','输入动作、参数、变量或备注'))
      return
    }
    if(!references)index??=libraryIndex(items(),label)
    const groups=references?references():index(term)
    let macros=0,total=0
    const content=document.createDocumentFragment()
    for(const {path,macros:owners} of groups){
      const name=path.join(' / ')||'宏库'
      const heading=h('div','ml-path',icon('folder'),h('span','',name))
      heading.title=name
      content.append(heading)
      for(const owner of owners){
        macros++
        total+=owner.hits.length
        const summary=h('summary','',icon('down'),h('span','',owner.name),h('small','',owner.hits.length))
        summary.title=owner.name
        const section=h('details','',summary)
        section.open=true
        for(const row of owner.hits)section.append(result(owner,row,term))
        content.append(section)
      }
    }
    if(total)status.textContent=macros+' 个宏 · '+total+(references?' 处引用':' 个步骤')
    else content.append(h('p','',references?'没有找到变量引用':'没有匹配的步骤'))
    results.append(content)
  }
  function schedule(){
    clearTimeout(timer)
    timer=setTimeout(render,100)
  }
  function invalidate(){
    index=undefined
    if(visible())schedule()
  }
  function update(){
    if(jumping)return
    if(panel.hidden){
      previous=selectedTab()
      restoreClosed=false
      mode()
    }
    if(visible())render()
    else{
      clearTimeout(timer)
      timer=index=undefined
      results.replaceChildren()
      unmark()
    }
  }
  function mode(path,lookup){
    references=lookup
    search.hidden=!!lookup
    controls.toggle.hidden=!!lookup
    if(lookup)controls.reset()
    heading.textContent=lookup?'引用 · '+path:'搜索宏库'
    heading.title=heading.textContent
  }
  function focus(){
    if(references){mode();render()}
    field.focus()
    field.select()
  }
  function open(expand=false){
    if(side.hidden){
      openSide()
      restoreClosed=true
    }
    if(panel.hidden)selectPanel(panel.id)
    focus()
    if(expand)controls.show()
  }
  function showReferences(path,lookup){
    mode(path,lookup)
    if(side.hidden)openSide()
    selectPanel(panel.id)
    role('library-find-close').focus()
  }
  function close(){
    controls.reset()
    const hide=restoreClosed
    const target=previous&&!previous.hidden?previous:side.querySelector('.side-tabs button:not([hidden])')
    selectPanel(target.getAttribute('aria-controls'))
    if(hide)openSide(false)
    else dismissOverlay()
  }
  function key(e){
    if(e.defaultPrevented||e.isComposing)return false
    const key=e.key.toLowerCase()
    if((e.ctrlKey||e.metaKey)&&e.shiftKey&&!e.altKey&&(key==='f'||key==='h')){
      e.preventDefault()
      open(key==='h')
      return true
    }
    if(!visible()||(!panel.contains(e.target)&&e.target!==tab))return false
    if(e.key==='Escape'){
      e.preventDefault()
      close()
      return true
    }
    if(e.target===field&&e.key==='Enter'){
      e.preventDefault()
      if(timer)render()
      jump(results.querySelector('details[open] .ml-hit'))
      return true
    }
    return false
  }
  field.oninput=schedule
  tab.addEventListener('click',focus)
  role('library-find-close').onclick=close
  side.addEventListener('panelchange',update)
  side.addEventListener('layoutchange',update)
  return {key,invalidate,unmark,showReferences}
}
