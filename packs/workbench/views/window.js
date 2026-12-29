import {h,icon} from '../../../sdk/platform/dom.js'

const send = action => window.rmtPost('window:'+action)

function button(name,label,action) {
  const el = h('button','',icon(name))
  el.title = el.ariaLabel = label
  el.onclick = action
  return el
}

export function mountWindow(top, report) {
  const minimize = button('minimize','最小化',() => send('minimize'))
  const maximize = button('maximize','最大化',() => send('maximize'))
  const close = button('close','关闭',() => send('close'))
  close.className = 'window-close'
  top.append(h('div','window-controls',minimize,maximize,close))
  window.rmtWindowState = (maximized,trayAvailable) => {
    close.title = close.ariaLabel = trayAvailable ? '隐藏到系统托盘' : '关闭'
    document.documentElement.classList.toggle('maximized',maximized)
    maximize.replaceChildren(icon(maximized ? 'restoreWindow' : 'maximize'))
    maximize.title = maximize.ariaLabel = maximized ? '还原' : '最大化'
  }
  window.rmtWindowError = report
  send('query')
  const surface = e => !e.target.closest('button,input,.window-controls')
  top.ondblclick = e => {
    if (e.button === 0 && surface(e)) send('maximize')
  }
  let origin
  top.onpointerdown = e => {
    origin = e.button === 0 && surface(e) ? e : null
  }
  window.addEventListener('pointermove',e => {
    if (!origin || e.pointerId !== origin.pointerId) return
    if (!(e.buttons & 1)) { origin = null; return }
    if (Math.hypot(e.screenX-origin.screenX,e.screenY-origin.screenY)<4) return
    origin = null
    send('drag')
  })
  window.addEventListener('pointerup',() => origin = null)
  window.addEventListener('pointercancel',() => origin = null)
  for (const edge of ['n','s','w','e','nw','ne','sw','se']) {
    const handle = h('div','window-edge '+edge)
    handle.onpointerdown = e => {
      if (e.button === 0 && !document.documentElement.classList.contains('maximized')) {
        e.preventDefault()
        send(edge)
      }
    }
    document.body.append(handle)
  }
}
