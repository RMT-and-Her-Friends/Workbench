// The workbench owns layout and visibility. Views provide the panels.
const buttonFor=name=>document.querySelector('[data-role="'+name+'"]')
const controlled=button=>document.getElementById(button.getAttribute('aria-controls'))
function preference(key){
  try{return localStorage.getItem('sidebar.'+key)!=='closed'}catch{return true}
}
function remember(key,open){
  try{localStorage.setItem('sidebar.'+key,open?'open':'closed')}catch{}
}
function setGroup(button,open){
  controlled(button).hidden=!open
  button.ariaExpanded=String(open)
}
for(const button of document.querySelectorAll('.nav-heading [aria-controls]')){
  setGroup(button,preference(button.dataset.role))
  button.onclick=()=>{
    const open=controlled(button).hidden
    setGroup(button,open)
    remember(button.dataset.role,open)
  }
}
export function revealGroup(name){
  const button=buttonFor(name)
  if(controlled(button).hidden)button.click()
}

const toggle=buttonFor('right-sidebar-toggle')
export const side=controlled(toggle)
const tabs=[...side.querySelectorAll('.side-tabs button')]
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
  side.hidden=!open
  if(!narrow.matches&&!temporary)remember('right',open)
  toggle.ariaExpanded=String(open)
  toggle.ariaLabel=toggle.title=open?'收起右侧栏':'展开右侧栏'
  if(!open)side.dispatchEvent(new Event('sideclose'))
  side.dispatchEvent(new Event('layoutchange'))
}
export function dismissOverlay(){
  if(!narrow.matches||side.hidden)return false
  openSide(false)
  return true
}
export const insideSide=target=>side.contains(target)||toggle.contains(target)
for(const tab of tabs)tab.onclick=()=>selectPanel(controlled(tab).id)
toggle.onclick=()=>openSide(side.hidden)
document.addEventListener('pointerdown',e=>{
  if(e.target.closest('.ext-approval'))return
  if(!insideSide(e.target))dismissOverlay()
})
narrow.onchange=()=>openSide(!narrow.matches&&preference('right'))
sideContext('chat')
openSide(!narrow.matches&&preference('right'))
