import {h} from '../dom.js'
import {config} from '../resources.js'


export const spacer = () => h('div','grow')
export function input(label, type = 'text') {
  const el = h('input')
  el.type = type
  el.placeholder = label
  el.ariaLabel = label
  el.spellcheck = false
  return el
}

// Use pointer capture for internal drags.
export function drag(node, onMove, onDrop, ignore = '[data-no-drag]') {
  node.addEventListener('pointerdown', first => {
    if (first.button !== 0 || first.target.closest(ignore)) return
    let started = false, cancelled = false, frame, pending
    const paint = () => {frame = null;onMove(pending,first)}
    const move = event => {
      if (cancelled || event.pointerId !== first.pointerId) return
      if (!started && Math.hypot(first.clientX - event.clientX, first.clientY - event.clientY) < config.limits.tabDrag) return
      if (!started) {
        if (!node.isConnected) return finish(event)
        started = true
        node.setPointerCapture(first.pointerId)
        node.classList.add('dragging')
      }
      pending = event
      frame ??= requestAnimationFrame(paint)
    }
    const finish = event => {
      if (event.pointerId !== first.pointerId) return
      document.removeEventListener('pointermove', move)
      document.removeEventListener('pointerup', finish)
      document.removeEventListener('pointercancel', finish)
      document.removeEventListener('keydown',escape,true)
      window.removeEventListener('blur',cancel)
      node.removeEventListener('lostpointercapture',cancel)
      if (!started) return
      if (frame!=null) cancelAnimationFrame(frame)
      if (!cancelled && event.type==='pointerup' && node.isConnected) onMove(event,first)
      node.classList.remove('dragging')
      if (event.type==='pointerup') {
        const suppress = e => {
          if (!e.detail || (e.pointerId!=null && e.pointerId!==first.pointerId)) return
          e.stopImmediatePropagation()
          e.preventDefault()
        }
        document.addEventListener('click',suppress,true)
        setTimeout(() => document.removeEventListener('click',suppress,true),0)
      }
      if (!cancelled) onDrop(event,event.type !== 'pointerup' || !node.isConnected)
    }
    const cancel = () => finish({pointerId:first.pointerId,type:'pointercancel'})
    const escape = e => {
      if (e.key !== 'Escape' || !started) return
      e.preventDefault()
      e.stopPropagation()
      // Keep capture through pointerup so its synthetic click cannot select a tab.
      if (cancelled) return
      cancelled = true
      if (frame!=null) cancelAnimationFrame(frame)
      node.classList.remove('dragging')
      onDrop(e,true)
    }
    document.addEventListener('keydown',escape,true)
    window.addEventListener('blur',cancel)
    node.addEventListener('lostpointercapture',cancel)
    document.addEventListener('pointermove',move)
    document.addEventListener('pointerup',finish)
    document.addEventListener('pointercancel',finish)
  })
}

export function grip(axis, measure, change, commit, label, reset, rollback) {
  const el = h('div','grip ' + axis)
  el.role = 'separator'
  el.ariaLabel = label
  el.setAttribute('aria-orientation',axis === 'x' ? 'vertical' : 'horizontal')
  el.tabIndex = 0
  const sync = () => {
    const value = Math.abs(Math.round(measure()))
    const parent = el.parentElement
    const max = axis==='x' ? parent?.clientWidth : parent?.clientHeight
    el.setAttribute('aria-valuemin',0)
    el.setAttribute('aria-valuemax',Math.max(max||0,value))
    el.setAttribute('aria-valuenow',value)
    el.setAttribute('aria-valuetext',value+' px')
  }
  el.onfocus = sync
  const coord = axis === 'x' ? 'clientX' : 'clientY'
  let resizing = false
  el.onpointerdown = start => {
    if (start.button !== 0 || resizing) return
    const initial = measure()
    el.setPointerCapture(start.pointerId)
    resizing = true
    const events = new AbortController()
    const {signal} = events
    let frame,latest
    const paint = () => { frame = null;change(initial+latest-start[coord]) }
    el.addEventListener('pointermove',event => {
      if (event.pointerId!==start.pointerId) return
      latest = event[coord]
      frame ??= requestAnimationFrame(paint)
    },{signal})
    const finish = event => {
      if (event.pointerId!=null && event.pointerId!==start.pointerId) return
      events.abort()
      resizing = false
      if (frame!=null) cancelAnimationFrame(frame)
      if (el.hasPointerCapture(start.pointerId)) el.releasePointerCapture(start.pointerId)
      if (event.type==='pointerup' && el.isConnected && event[coord]!==start[coord]) {
        latest = event[coord]
        paint()
        commit()
      } else rollback()
      sync()
    }
    for (const type of ['pointerup','pointercancel','lostpointercapture'])
      el.addEventListener(type,finish,{signal})
    window.addEventListener('blur',finish,{signal})
    document.addEventListener('keydown',event=>{
      if (event.key!=='Escape') return
      event.preventDefault()
      event.stopPropagation()
      finish(event)
    },{signal,capture:true})
  }
  el.onkeydown = event => {
    if (resizing) return
    const keys = axis === 'x' ? ['ArrowLeft','ArrowRight'] : ['ArrowUp','ArrowDown']
    if (!keys.includes(event.key)) return
    event.preventDefault()
    change(measure() + (event.key === keys[0] ? -1 : 1) * config.limits.resizeStep)
    commit()
    sync()
  }
  el.ondblclick = () => { reset(); commit();sync() }
  return el
}

export function tabKeys(event) {
  if (!event.target.matches('[role=tab]') || event.altKey || event.ctrlKey || event.metaKey) return
  const tabs = [...event.currentTarget.querySelectorAll('[role=tab]')]
  const i = tabs.indexOf(event.target)
  const dest = {ArrowLeft:i-1,ArrowRight:i+1,Home:0,End:tabs.length-1}[event.key]
  if (!Number.isInteger(dest)) return
  event.preventDefault()
  const tab = tabs[(dest+tabs.length)%tabs.length]
  if (tab!==event.target) {
    const id = tab.id
    tab.click()
    document.getElementById(id)?.focus()
  }
}
