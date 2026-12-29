import {listen} from './bridge.js'
import {h,icon} from '../../sdk/core.js'
import {side,openSide,dismissOverlay,selectPanel} from '../../sdk/workspace.js'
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
    controls.updateSelection()
  }
  function jump(button){
    if(timer){
      render()
      const {ownerId,stepId}=button.dataset
      const step=stepId===undefined?':not([data-step-id])':'[data-step-id="'+CSS.escape(stepId)+'"]'
      button=results.querySelector('[data-owner-id="'+CSS.escape(ownerId)+'"]'+step)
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
      controls.updateSelection()
    }finally{jumping=false}
  }
  function result(owner,row,term,kind='step'){
    const title=row.usage?h('span','',row.title):excerpt(row.title,term)
    const text=h('span','ml-hit-text',title)
    if(row.usage)text.append(h('span','',row.usage))
    else if(!row.title.toLowerCase().includes(term))text.append(excerpt(row.text,term))
    const button=h('button','ml-hit',h('small','',row.order),text)
    if(row.disabled)button.append(h('small','','已禁用'))
    Object.assign(button.dataset,{role:'library-hit',ownerId:owner.id,hitKind:kind})
    if(row.id!==undefined)button.dataset.stepId=row.id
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
      results.append(h('p','','输入宏名、文件夹名、步骤、变量或备注'))
      return
    }
    if(!references)index??=libraryIndex(items(),label)
    const groups=references?references():index(term)
    let folderCount=0,macros=0,total=0
    const content=document.createDocumentFragment()
    for(const {path,folders=[],macros:owners} of groups){
      const name=path.join(' / ')||'宏库'
      const heading=h('div','ml-path',icon('folder'),h('span','',name))
      heading.title=name
      content.append(heading)
      for(const folder of folders){
        folderCount++
        total++
        content.append(result(folder,{order:'文件夹',title:folder.name},term,'folder'))
      }
      for(const owner of owners){
        macros++
        if(owner.nameMatch){
          total++
          content.append(result(owner,{order:'宏',title:owner.name},term,'macro'))
        }
        if(!owner.hits.length)continue
        total+=owner.hits.length
        const summary=h('summary','',icon('down'),h('span','',owner.nameMatch?'宏内匹配':owner.name),h('small','',owner.hits.length))
        summary.title=owner.name
        const section=h('details','',summary)
        section.open=true
        for(const row of owner.hits)section.append(result(owner,row,term))
        content.append(section)
      }
    }
    if(total)status.textContent=[folderCount&&folderCount+' 个文件夹',macros&&macros+' 个宏',
      total+(references?' 处引用':' 处匹配')].filter(Boolean).join(' · ')
    else content.append(h('p','',references?'没有找到变量引用':'没有匹配的结果'))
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
  function jumpFirst(){
    if(timer)render()
    jump(results.querySelector(':scope > .ml-hit, details[open] .ml-hit'))
  }
  field.oninput=schedule
  tab.addEventListener('click',focus)
  role('library-find-close').onclick=close
  listen(side,'panelchange',update)
  listen(side,'layoutchange',update)
  return {open,close,jumpFirst,invalidate,unmark,showReferences}
}
