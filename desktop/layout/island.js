const channel = new BroadcastChannel('workbench-island')
const send = (type, extra={}) => channel.postMessage({type,...extra})
const action = value => send('action', {action:value})
const shell = document.getElementById('diShell')
const inside = document.getElementById('tdInside')
const wake = document.getElementById('tdWake')
const tideBox = {w:0,h:0,vw:0,vh:0,W:0,H:0,frame:0,last:0}
let openRun = false
let state, drag, suppressClick = false
let lastBounds = '', pending, moving = false

// 只保留最后一个动画帧，原生窗口移动慢时不会累积待处理的尺寸。
async function moveWindow(bounds) {
  pending = bounds
  if (moving) return
  moving = true
  try {
    while (pending) {
      const next = pending
      pending = null
      await window.__TAURI__.core.invoke('dock_island',next)
    }
  } finally { moving = false }
}
function tideLayout() {
  const {thin,edge,ratio,shape} = state
  const vertical = edge==='左侧'||edge==='右侧'
  const bounds = {edge,ratio,gap:shape==='胶囊'&&!thin?7:0,
    width:thin?(vertical?14:106):tideBox.w,
    height:thin?(vertical?106:14):tideBox.h}
  const key = JSON.stringify(bounds)
  if (lastBounds === key) return
  lastBounds = key
  moveWindow(bounds)
}
function measure() {
  const b = tideBox
  const vertical = ['左侧','右侧'].includes(state.edge)
  const scale = Math.min(state.size/100,(screen.availWidth-14)/402,(screen.availHeight-16)/390)
  inside.style.transform = 'translate(-50%,-50%) scale('+scale+')'
  shell.style.setProperty('--body-limit',screen.availHeight*.58+'px')
  shell.style.setProperty('--thin-w',vertical?'4px':'86px')
  shell.style.setProperty('--thin-h',vertical?'86px':'4px')
  b.W = state.thin ? (vertical?4:86) : Math.ceil(inside.offsetWidth*scale)
  b.H = state.thin ? (vertical?86:4) : Math.ceil(inside.offsetHeight*scale)
  if (!b.w || !state.motion || drag || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    cancelAnimationFrame(b.frame)
    Object.assign(b,{frame:0,w:b.W,h:b.H,vw:0,vh:0})
    tideLayout()
  } else if (!b.frame) {
    b.last=performance.now()
    b.frame=requestAnimationFrame(tideTick)
  }
}

channel.onmessage = ({data}) => {
  state = JSON.parse(data)
  openRun = state.open
  document.body.dataset.density = state.density
  document.body.classList.toggle('dark',state.dark)
  document.body.style.setProperty('--c',state.accent)
  shell.className = ['tdShell',openRun?'tdWide':'tdNarrow',state.thin?'tdThin':'',
    state.shape==='刘海'?'tdNotch':'',{'顶部':'tdTop','底部':'tdBottom','左侧':'tdLeft','右侧':'tdRight'}[state.edge]].join(' ')
  shell.dataset.theme = state.theme
  wake.hidden = !state.thin
  const view = document.createElement('template')
  view.innerHTML = state.markup
  for (const el of view.content.querySelectorAll('*')) {
    if (el.hasAttribute('onclick')) el.dataset.action = el.getAttribute('onclick')
    for (const attr of [...el.attributes]) if (attr.name.startsWith('on')) el.removeAttribute(attr.name)
  }
  const scroll = inside.querySelector('.diBody')?.scrollTop || 0
  diPatch(inside,view.content)
  const body = inside.querySelector('.diBody')
  if (body) body.scrollTop = scroll
  measure()
}
const live = document.getElementById('live')
live.onpointerenter = () => send('enter')
live.onpointerleave = () => { if (!drag) send('leave') }
wake.onclick = () => action('diOpen(true)')
shell.onclick = e => {
  const target = e.target.closest('[data-action]')
  if (target && !suppressClick) action(target.dataset.action)
}
shell.onwheel = e => {
  if (!openRun) send('wheel',{delta:e.deltaY>0?1:-1})
}
shell.onpointerover = e => {
  const tab = e.target.closest('.tdHead [data-action^="diTab"]')
  if (tab) send('hover',{tab:tab.textContent.trim().slice(0,2)})
}
shell.onpointerout = e => {
  if (e.target.closest('.tdHead [data-action^="diTab"]')) send('unhover')
}
shell.ondblclick = e => { if(e.target.closest('.diGrip')) action('diDock()') }
shell.onpointerdown = e => {
  if(e.button!==0 || !e.target.closest('.diGrip,.tdMini')) return
  e.preventDefault()
  e.target.closest('.diGrip,.tdMini').setPointerCapture(e.pointerId)
  drag = {x:e.screenX,y:e.screenY}
}
window.onpointermove = e => {
  if (!drag || (!drag.edge && Math.hypot(e.screenX-drag.x,e.screenY-drag.y)<6)) return
  const x = e.screenX-screen.availLeft, y = e.screenY-screen.availTop
  const w = screen.availWidth, h = screen.availHeight
  const distances = [y,h-y,x,w-x]
  const n = distances.indexOf(Math.min(...distances))
  drag.edge = ['顶部','底部','左侧','右侧'][n]
  drag.ratio = Math.max(.03,Math.min(.97,n>=2?y/h:x/w))
  send('dock',{edge:drag.edge,ratio:drag.ratio,dragging:true})
}
function release() {
  if (drag?.edge) {
    suppressClick = true
    setTimeout(()=>suppressClick=false,180)
    send('dock',{edge:drag.edge,ratio:drag.ratio,dragging:false})
  }
  drag = null
}
window.onpointerup = window.onpointercancel = window.onblur = release
window.onkeydown = e => {
  if (e.key==='Escape') action('diOpen(false)')
  if (e.ctrlKey && e.altKey && e.key==='End') action('diPanic()')
}
send('ready')
let covered = false
setInterval(async () => {
  const cover = await window.__TAURI__.core.invoke('fullscreen_cover')
  if (covered !== cover) {
    covered = cover
    send('cover',{cover})
  }
}, 750)
