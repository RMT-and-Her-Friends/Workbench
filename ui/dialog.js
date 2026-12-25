import {config} from './resources.js'
import {h, icon, button} from './dom.js'

export class Dialogs {
  constructor({t, notices}) {
    this.t = t
    this.notices = notices
    this.el = document.getElementById('overlay')
    this.el.addEventListener('cancel', event => {
      event.preventDefault()
      this.finish(null)
    })
    this.el.addEventListener('mousedown', event => {
      if (event.target === this.el && this.el.classList.contains('picker')) this.finish(null)
    })
  }
  get open() { return this.el.open }
  show(cls, title, ...contents) {
    if (this.open) this.finish(null)
    this.el.className = cls
    this.el.ariaLabel = title
    this.el.replaceChildren(...contents)
    this.el.showModal()
    return new Promise(resolve => { this.resolve = resolve })
  }
  finish = value => {
    if (!this.open) return
    this.el.close()
    this.el.onkeydown = null
    this.el.replaceChildren()
    const resolve = this.resolve
    this.resolve = undefined
    resolve?.(value)
  }
  choose(title, detail = '', ids = ['cancel','confirm']) {
    const actions = ids.map((id,i) => button(null,this.t(id),() => this.finish(id==='cancel'?null:id),
      i===ids.length-1?'primary':'quiet',true))
    return this.show('question',title,h('h3','',title),h('div','message',detail),h('footer','',...actions))
  }
  async confirm(id, detail) {
    return !!await this.choose(this.t(id), detail)
  }
  async picker(title, source) {
    const input = h('input')
    input.placeholder = input.ariaLabel = title
    const list = h('div','choices')
    list.role = 'listbox'
    list.id = 'picker-options'
    list.ariaLabel = title
    input.role = 'combobox'
    input.setAttribute('aria-controls',list.id)
    input.setAttribute('aria-expanded','true')
    input.setAttribute('aria-autocomplete','list')
    const result = this.show('picker',title,h('header','',icon('search'),input),list)
    let items, at
    const highlight = i => {
      if (!items.length) return
      list.children[at]?.classList.remove('current')
      list.children[at]?.setAttribute('aria-selected','false')
      at = (i+items.length)%items.length
      list.children[at].classList.add('current')
      list.children[at].setAttribute('aria-selected','true')
      input.setAttribute('aria-activedescendant',list.children[at].id)
      list.children[at].scrollIntoView({block:'nearest'})
    }
    const index = source.filter(Boolean).map(item=>[item,[item.label,item.detail,item.search].join(' ').toLowerCase()])
    input.oninput = () => {
      const parts = input.value.trim().toLowerCase().split(/\s+/)
      items = []
      for (const [item,text] of index) {
        if (parts.every(q=>text.includes(q))) items.push(item)
        if (items.length===config.limits.picker) break
      }
      input.removeAttribute('aria-activedescendant')
      at = 0
      list.replaceChildren(...items.map((item,i) => {
        const b = button(item.glyph || 'right',item.label,() => this.finish(item),i?'':'current',true)
        if (item.detail) b.append(h('small','',item.detail))
        b.tabIndex = -1
        b.id = 'option-'+i
        b.role = 'option'
        b.setAttribute('aria-selected',i===0)
        b.onpointermove = () => {if (i!==at) highlight(i)}
        return b
      }))
      if (items.length) highlight(0)
      else list.append(h('div','muted pad',this.t('noMatches')))
    }
    input.onkeydown = e => {
      if (e.isComposing) return
      if (e.key==='Enter' && items[at]) this.finish(items[at])
      if (['ArrowDown','ArrowUp'].includes(e.key)) {
        e.preventDefault()
        highlight(at+(e.key==='ArrowDown'?1:-1))
      }
    }
    input.oninput()
    input.focus()
    const item = await result
    // The picker ends at selection. A running command owns its own busy state.
    if (item) this.notices.guard(item.run)()
  }
}

export class Menu {
  constructor({scope, notices}) {
    this.notices = notices
    this.el = h('div','menu')
    this.el.role = 'menu'
    this.el.hidden = true
    document.body.append(this.el)
    scope.own(() => this.el.remove())
    scope.listen(document,'pointerdown',e => { if (!this.el.contains(e.target)) this.close() },true)
    scope.listen(window,'blur',this.close)
    scope.listen(window,'resize',this.close)
    scope.listen(document,'keydown',this.keydown,true)
  }
  close = () => {
    if (this.el.hidden) return
    this.el.hidden = true
    this.el.replaceChildren()
    this.previous?.focus?.({preventScroll:true})
  }
  keydown = event => {
    if (this.el.hidden) return
    if (event.key === 'Escape' || event.key === 'Tab') {
      event.preventDefault()
      this.close()
    } else if (['ArrowDown','ArrowUp'].includes(event.key)) {
      event.preventDefault()
      const items = [...this.el.querySelectorAll('button')]
      const n = items.indexOf(document.activeElement) + (event.key === 'ArrowDown' ? 1 : -1)
      items[(n + items.length) % items.length]?.focus()
    }
  }
  show(anchor, items) {
    this.close()
    this.previous = document.activeElement
    const rect = anchor.getBoundingClientRect?.()
    const x = rect?.left ?? anchor.clientX
    const y = rect?.bottom ?? anchor.clientY
    const nodes = []
    for (const item of items) {
      if (!item) {
        if (nodes.length && nodes.at(-1).tagName !== 'HR') nodes.push(h('hr'))
        continue
      }
      const el = button(item.glyph,item.label,() => {
        this.close()
        this.notices.guard(item.run)()
      },'',true)
      el.role = 'menuitem'
      if (item.detail) el.append(h('small','',item.detail))
      nodes.push(el)
    }
    if (nodes.at(-1)?.tagName === 'HR') nodes.pop()
    if (!nodes.length) return
    this.el.replaceChildren(...nodes)
    this.el.hidden = false
    this.el.style.left = Math.max(0,Math.min(x,innerWidth-this.el.offsetWidth))+'px'
    this.el.style.top = Math.max(0,Math.min(y,innerHeight-this.el.offsetHeight))+'px'
    this.el.querySelector('button')?.focus({preventScroll:true})
  }
}
