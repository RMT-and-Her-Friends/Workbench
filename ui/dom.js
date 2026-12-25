export function h(tag, cls, ...children) {
  const el = document.createElement(tag)
  if (cls) el.className = cls
  for (const child of children) if (child != null) el.append(child)
  return el
}

import {icons as paths} from './resources.js'
export function icon(id) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg','svg')
  svg.setAttribute('viewBox','0 0 24 24')
  svg.setAttribute('aria-hidden','true')
  const path = document.createElementNS(svg.namespaceURI,'path')
  path.setAttribute('d',Object.hasOwn(paths,id) ? paths[id] : paths.dot)
  svg.classList.add('icon', Object.hasOwn(paths,id) ? 'i-'+id : 'i-dot')
  svg.append(path)
  return svg
}

export function button(glyph, title, click, cls='', text=false) {
  const el = h('button',cls, glyph ? icon(glyph) : null, text ? h('span','caption',title) : null)
  el.title = title
  el.ariaLabel = title
  el.type = 'button'
  el.onclick = e => { e.stopPropagation(); click(e) }
  return el
}

export function selectBox(options, selected, update) {
  const el = h('select')
  if (!options.some(([id])=>id===selected)) {
    el.add(new Option(selected || '—',selected))
    el.options[0].disabled = true
    el.classList.add('missing')
  }
  for (const [id,label] of options) el.add(new Option(label,id))
  el.value = selected
  el.onchange = () => update(el.value)
  return el
}
