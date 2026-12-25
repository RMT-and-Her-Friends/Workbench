import {config} from '../resources.js'
import {button,h,icon} from '../dom.js'

const send = action => window.rmtPost('window:'+action)

export class WindowControls {
  el = h('div','window-controls')
  constructor({scope,t,notices,capabilities},top) {
    const maximize = button('maximize',t('maximize'),() => send('maximize'))
    this.localize = () => {
      const id = this.maximized ? 'restoreWindow' : 'maximize'
      maximize.replaceChildren(icon(id))
      maximize.title = maximize.ariaLabel = t(id)
      this.el.replaceChildren(button('minimize',t('minimize'),() => send('minimize')),
        maximize,button('close',t('closeWindow'),() => window.rmtRequestClose(),'window-close'))
    }
    window.rmtWindowState = maximized => {
      this.maximized = maximized
      document.documentElement.classList.toggle('maximized',maximized)
      this.localize()
    }
    scope.own(() => {delete window.rmtWindowState})
    window.rmtWindowError = code => notices.report({code})
    scope.own(()=>{delete window.rmtWindowError})
    send('query')
    const surface = e => !e.target.closest('button,input,.window-controls')
    scope.listen(top,'dblclick',e => {
      if (e.button === 0 && surface(e)) send('maximize')
    })
    let origin
    scope.listen(top,'pointerdown',e => {
      origin = e.button === 0 && surface(e) ? e : null
    })
    scope.listen(window,'pointermove',e => {
      if (!origin || e.pointerId !== origin.pointerId) return
      if (!(e.buttons & 1)) { origin = null;return }
      if (Math.hypot(e.screenX-origin.screenX,e.screenY-origin.screenY)<config.limits.windowDrag) return
      origin = null
      send('drag')
    })
    scope.listen(window,'pointerup',() => {origin = null})
    scope.listen(window,'pointercancel',() => {origin = null})
    if (capabilities.resizeEdges) {
      for (const edge of ['n','s','w','e','nw','ne','sw','se']) {
        const handle = h('div','window-edge '+edge)
        handle.onpointerdown = e => {
          if (e.button === 0 && !this.maximized) {e.preventDefault();send(edge)}
        }
        document.body.append(handle)
        scope.own(() => handle.remove())
      }
    }
  }
}
