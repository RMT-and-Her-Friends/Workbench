// The workbench owns layout and visibility. Views provide the panels.
const buttonFor=name=>document.querySelector('[data-role="'+name+'"]')
const controlled=button=>document.getElementById(button.getAttribute('aria-controls'))
function preference(key){
  try{return (globalThis.workspaceStorage??localStorage).getItem('sidebar.'+key)!=='closed'}catch{return true}
}
function remember(key,open){
  try{(globalThis.workspaceStorage??localStorage).setItem('sidebar.'+key,open?'open':'closed')}catch{}
}
function setGroup(button,open){
  controlled(button).hidden=!open
  button.ariaExpanded=String(open)
}
function initGroups(){
  for(const button of document.querySelectorAll('.nav-heading [aria-controls]')){
    if(button.onclick)continue
    setGroup(button,preference(button.dataset.role))
    button.onclick=()=>{
      const open=controlled(button).hidden
      setGroup(button,open)
      remember(button.dataset.role,open)
    }
  }
}
export function revealGroup(name){
  const button=buttonFor(name)
  if(button&&controlled(button).hidden)button.click()
}

const toggle=buttonFor('right-sidebar-toggle')
export const side=controlled(toggle)
let tabs=[]
const narrow=matchMedia('(max-width: 1040px)')
let context
export function selectPanel(id){
  if(!tabs.some(tab=>!tab.hidden&&controlled(tab).id===id))
    id=controlled(tabs.find(tab=>!tab.hidden)).id
  for(const tab of tabs){
    const panel=controlled(tab)
    panel.hidden=panel.id!==id
    tab.ariaPressed=String(!panel.hidden)
  }
  side.dispatchEvent(new Event('panelchange'))
}
export function sideContext(next){
  if(next===context)return
  context=next
  for(const tab of tabs)tab.hidden=tab.hasAttribute('data-unavailable')||!!tab.dataset.sideFor&&tab.dataset.sideFor!==context
  selectPanel(controlled(tabs.find(tab=>!tab.hidden)).id)
}
export function openSide(open=true,temporary=false){
  if(temporary&&narrow.matches)return
  if(side.hidden===!open && toggle.hasAttribute('aria-expanded'))return
  const restore=!open&&side.contains(document.activeElement)
  side.hidden=!open
  if(!narrow.matches&&!temporary)remember('right',open)
  toggle.ariaExpanded=String(open)
  toggle.ariaLabel=toggle.title=open?'收起右侧栏':'展开右侧栏'
  if(!open)side.dispatchEvent(new Event('sideclose'))
  side.dispatchEvent(new Event('layoutchange'))
  if(restore)toggle.focus({preventScroll:true})
  if(open&&narrow.matches)tabs.find(tab=>!tab.hidden&&tab.ariaPressed==='true')?.focus()
}
export const overlayOpen=()=>narrow.matches&&!side.hidden
export function dismissOverlay(){
  if(!overlayOpen())return false
  openSide(false)
  return true
}
export const insideSide=target=>side.contains(target)||toggle.contains(target)
export function refreshLayout(){
  initGroups()
  const previous=tabs.find(tab=>tab.isConnected&&tab.ariaPressed==='true')
  tabs=[...side.querySelectorAll('.side-tabs button')]
  for(const tab of tabs){
    tab.onclick=()=>selectPanel(controlled(tab).id)
    tab.hidden=tab.hasAttribute('data-unavailable')||!!tab.dataset.sideFor&&tab.dataset.sideFor!==context
  }
  const preferred=tabs.find(tab=>!tab.hidden&&tab.dataset.sideFor===context)
  selectPanel(controlled(preferred||previous||tabs.find(tab=>!tab.hidden)).id)
  buttonFor('home-install').hidden=!!document.querySelector('.dock [data-contribution]')
}
toggle.onclick=()=>openSide(side.hidden)
// On small windows the panel covers the editor and composer. Keep Tab within
// visible controls, but let shortcuts and deliberate clicks leave the panel.
document.addEventListener('keydown',event=>{
  if(!narrow.matches||side.hidden||event.key!=='Tab'||event.defaultPrevented||
     event.altKey||event.ctrlKey||event.metaKey||!insideSide(event.target))return
  const items=[...side.querySelectorAll('button,input,textarea,select,summary,a[href],[tabindex],[contenteditable=true]')]
    .filter(el=>el.tabIndex>=0&&!el.matches(':disabled')&&!el.closest('[inert]')&&el.checkVisibility({visibilityProperty:true}))
  const i=items.indexOf(event.target)
  if(i<0||(event.shiftKey?i===0:i===items.length-1)){
    event.preventDefault()
    items.at(event.shiftKey?-1:0)?.focus()
  }
})
document.addEventListener('focusin',event=>{
  if(!insideSide(event.target)&&!event.target.closest('dialog,[popover],.ext-approval'))dismissOverlay()
})
document.addEventListener('pointerdown',e=>{
  if(e.target.closest('.ext-approval'))return
  if(!insideSide(e.target))dismissOverlay()
})
narrow.onchange=()=>openSide(!narrow.matches&&preference('right'))
context='home'
refreshLayout()
openSide(!narrow.matches&&preference('right'))
