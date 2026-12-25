import {config,settings,languages} from '../resources.js'
import {h,icon,button,selectBox} from '../dom.js'
import {chord,displayKey} from '../core/commands.js'
import {input,spacer} from './components.js'

function names(t,id) {
  const def = settings[id]
  if (def.kind === 'enum') return def.values.map(value => [value,id === 'lang' ? languages[value].localeName : t(value)])
  return Array.from({length:def.max-def.min+1},(_,i) => [String(i+def.min),String(i+def.min)])
}

export async function selectPreference({t,prefs,dialogs},id) {
  await dialogs.picker(t(id),names(t,id).map(([value,label]) => ({
    label,glyph:prefs.values[id] === value ? 'check' : settings[id].icon,
    run:() => prefs.set(id,value)
  })))
}

export function preferences(app) {
  const {t,prefs,commands} = app
  const content = h('div','preferences')
  const display = () => {
    const fields = h('div','fields scroll')
    const controls = new Map()
    const syncContributions = () => {
      for (const [id,field] of controls) if (!prefs.contributed.has(id)) {
        field.parentElement.remove()
        controls.delete(id)
      }
      for (const [id,def] of prefs.contributed) {
        let field = controls.get(id)
        if (!field) {
          const update = value => {
            try { prefs.set(id,value) }
            catch (error) { app.notices.report(error);syncContributions() }
          }
          if (def.kind==='enum') {
            field = selectBox(def.values.map(v=>[v,def.labels[v][prefs.values.lang]]),prefs.get(id),update)
          } else {
            field = h('input')
            field.type = def.kind==='integer' ? 'number' : 'checkbox'
            if (def.kind==='integer') {
              field.min = def.min
              field.max = def.max
              field.onchange = () => update(field.valueAsNumber)
            } else field.onchange = () => update(field.checked)
          }
          field.dataset.preference = id
          fields.append(h('label','setting',h('span','',def.title[prefs.values.lang],h('small','',def.owner)),field))
          controls.set(id,field)
        }
        if (def.kind==='boolean') field.checked = prefs.get(id)
        else if (field.value!==String(prefs.get(id))) field.value = prefs.get(id)
      }
    }
    content.syncContributions = syncContributions
    const choices = id => {
      const row = h('div',id === 'theme' ? 'theme-options' : 'density-options')
      for (const [key,label] of names(t,id)) {
        const b = button(null,id==='theme' && key==='system' ? t('systemTheme') : label,() => {
          prefs.set(id,key)
          for (const el of row.children) el.setAttribute('aria-pressed',el === b)
        },'',true)
        b.dataset.option = key
        b.setAttribute('aria-pressed',prefs.values[id]===key)
        if (id === 'theme') b.prepend(h('span','theme-sample '+key))
        row.append(b)
      }
      return row
    }
    for (const id of config.appearance) {
      const def = settings[id], value = prefs.values[id]
      if (id === 'theme') {
        fields.append(h('h3','',t('themeChoice')),choices(id))
        continue
      }
      const title = h('span','',t(id))
      let field
      if (id === 'density') {
        field = choices(id)
        title.append(h('small','',t('densityHint')))
      } else field = selectBox(names(t,id),String(value),v => prefs.set(id,def.kind==='integer'?Number(v):v))
      field.ariaLabel = t(id)
      field.dataset.preference = id
      fields.append(h(id === 'density' ? 'div':'label','setting',title,field))
    }
    {
      const {layout} = app
      const width = h('span'), hint = h('small')
      const current = () => layout.effectiveSide ?? layout.values.side
      const step = sign => {
        const next = sign ? Math.min(layout.sideLimit,Math.max(config.limits.minSide,current()+sign*config.limits.resizeStep)) : config.layout.side
        layout.update({side:next})
      }
      const less = button('left',t('resizeSide'),() => step(-1))
      const more = button('right',t('resizeSide'),() => step(1))
      content.syncWidth = () => {
        width.textContent = current()+' px'
        hint.hidden = layout.values.side <= layout.sideLimit
        hint.textContent = hint.hidden ? '' : t('sideConstrained',{width:layout.values.side})
        less.disabled = current()<=config.limits.minSide
        more.disabled = current()>=layout.sideLimit
      }
      content.syncWidth()
      content.refresh = () => {
        content.syncWidth()
        for (const id of ['theme','density']) {
          for (const b of fields.querySelectorAll('.'+id+'-options button'))
            b.setAttribute('aria-pressed',b.dataset.option===prefs.values[id])
        }
        close.disabled = !app.context.tray
        close.checked = !!app.context.tray && prefs.values.closeToTray
      }
      fields.append(h('div','setting',h('span','',t('sideWidth'),hint),h('div','line',less,width,more,
        button('reload',t('resetWidth'),() => step(0)))))
    }
    const close = h('input')
    close.type = 'checkbox'
    close.checked = !!app.context.tray && prefs.values.closeToTray
    close.disabled = !app.context.tray
    close.onchange = () => prefs.set('closeToTray',close.checked)
    fields.append(h('label','setting',t('closeToTray'),close))
    syncContributions()
    content.replaceChildren(h('header','',icon('settings'),h('h3','',t('settings')),spacer(),commands.button('shortcuts',true)),
      fields,h('footer','',commands.button('resetSettings',true),spacer(),h('small','',t('immediate'))))
  }
  display()
  return content
}

export function keyboardShortcuts(app) {
  const {t,commands} = app
  const query = input(t('filter'),'search')
  const rows = h('div','shortcut-rows')
  const feedback = h('div','shortcut-message')
  feedback.role = 'status'
  let recording
  function reset() {
    recording = undefined
    feedback.classList.remove('error')
    feedback.textContent = t('recordHint')
  }
  function bind(id,key) {
    try {
      commands.setKey(id,key)
      rows.querySelector('[data-binding="'+id+'"]')?.focus({preventScroll:true})
    } catch (error) {
      feedback.classList.add('error')
      feedback.textContent = t(error.code)+' '+(error.detail || '')
    }
  }
  function render() {
    const q = query.value.trim().toLowerCase()
    const nodes = []
    for (const [id,command] of Object.entries(commands.catalog)) {
      if (command.hidden) continue
      const key = displayKey(commands.binding(id))
      const conflict = commands.conflicts.has(id)
      if (![t(id),id,key].join(' ').toLowerCase().includes(q)) continue
      const record = button('keyboard',key || t('unbound'),() => {
        reset()
        recording = id
        feedback.textContent = t('recording',{name:t(id)})
        render()
        rows.querySelector('.recording')?.focus({preventScroll:true})
      },recording === id ? 'binding recording' : 'binding',true)
      record.dataset.binding = id
      const clear = button('close',t('unbind'),() => bind(id,''))
      const restore = button('reload',t('resetKey'),() => bind(id,command.key))
      clear.disabled = !key
      restore.disabled = command.key === commands.binding(id)
      if (conflict) {
        record.classList.add('error')
        record.title = record.ariaLabel = [key,t('keyConflict'),t(commands.owner(id,commands.binding(id)))].join(' · ')
      }
      const label = [t(id),command.keyScope && t(command.keyScope)].filter(Boolean).join(' · ')
      nodes.push(h('div','line binding-row',icon(command.glyph),h('span','ellipsis',label),spacer(),record,clear,restore))
    }
    rows.replaceChildren(...nodes)
    if (!nodes.length) rows.append(h('div','empty',t('noMatches')))
  }
  query.oninput = () => { reset(); render() }
  reset()
  render()
  const el = h('section','keys-dialog',h('header','',icon('keyboard'),h('h3','',t('shortcuts'))),
    query,feedback,rows,h('footer','',commands.button('resetShortcuts',true)))
  el.refresh = () => {reset();render()}
  el.onkeydown = e => {
    if (!recording) return
    e.preventDefault()
    e.stopPropagation()
    if (e.key === 'Escape') {reset();render();query.focus();return}
    const key = chord(e)
    if (!key || e.repeat) return
    if (!e.ctrlKey && !e.metaKey && !e.altKey && !/^F\d+$/.test(e.key)) {
      feedback.textContent = t('modifierRequired')
      return
    }
    bind(recording,key)
  }
  return el
}
