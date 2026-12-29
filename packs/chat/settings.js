import {reviewAction} from './review.js'
import {h,icon} from '../../sdk/core.js'
import {request} from './bridge.js'
import {find,role,notify,detail,tool} from '../../sdk/workspace.js'

function modelOptions(list, selected, names, choose) {
  const rows = document.createDocumentFragment()
  for (const name of names) {
    const btn = h('button','',h('span','',name),icon('check'))
    btn.type = 'button'
    btn.title = name
    btn.ariaPressed = String(selected === name)
    btn.dataset.role = 'model-choice'
    btn.onclick = () => choose(name)
    rows.append(btn)
  }
  list.replaceChildren(rows)
}

async function changeConnection(params) {
  const result = await request('ai.configure',{...params,checkRunning:true})
  if (!result.interrupts) return result
  const {generating,waiting,assisting} = result.interrupts
  const impact = [generating && generating+' 个正在生成的对话',waiting && waiting+' 个等待确认的对话',
    assisting && assisting+' 个宏 AI 辅助任务'].filter(Boolean).join('、')
  const choice = await reviewAction('更改模型设置并停止任务？',
    '保存后将停止'+impact+'，并清除所有对话的临时授权。已执行的操作不会撤销。可取消并等待任务结束。',
    [['confirm-model-change','停止并保存','danger']])
  if (choice === 'confirm-model-change') return request('ai.configure',{...params,confirmStop:true})
}

let available = []
export function pickModel(settings, onSave) {
  if (!settings.model || !document.body.showPopover) return editSettings(settings,onSave)
  const list = h('div','options')
  const configure = h('button','',icon('settings'),'模型设置')
  const caption = h('span','',new URL(settings.base).host)
  const refresh = tool('refresh','刷新模型列表',load)
  const header = h('div','picker-header',caption,refresh)
  const popup = h('div','picker',header,list,configure)
  popup.popover = 'auto'
  document.body.append(popup)
  const anchor = role('model-picker').getBoundingClientRect()
  popup.style.left = Math.max(8,Math.min(anchor.left,window.innerWidth - 296)) + 'px'
  popup.style.bottom = (window.innerHeight - anchor.top + 8) + 'px'
  list.style.maxHeight = Math.max(72,Math.min(anchor.top-122,256)) + 'px'
  popup.ontoggle = () => {
    if (!popup.matches(':popover-open')) popup.remove()
  }
  configure.onclick = () => {
    popup.hidePopover()
    editSettings(settings,onSave)
  }
  function render() {
    modelOptions(list,settings.model,[...new Set([settings.model,...available])],async model => {
      popup.hidePopover()
      if (settings.model !== model) {
        try {
          const updated = await changeConnection({base:settings.base,model})
          if (updated) onSave(updated)
        }
        catch (error) { notify(detail(error)) }
      }
      role('composer').focus()
    })
  }
  async function load() {
    refresh.disabled = true
    caption.textContent = '正在获取模型…'
    try {
      const names = await request('ai.models',{base:settings.base})
      if (!popup.matches(':popover-open')) return
      available = names
      render()
      caption.textContent = new URL(settings.base).host
    } catch (error) {
      caption.textContent = detail(error)
      caption.title = detail(error)
    } finally { refresh.disabled = false }
  }
  render()
  popup.showPopover()
  if (!available.length) load()
}

export function editSettings(settings, onSave) {
  const dialog = find('#settings'), form = dialog.querySelector('form')
  const base = role('base'), model = role('model'), key = role('key')
  const clear = role('clear-key'), fetch = role('fetch-models'), save = role('save-settings')
  const models = find('#models'), hint = find('.feedback')
  let revision = 0, retain = settings.hasKey, saving = false, choices = []
  base.value = settings.base
  model.value = settings.model
  key.value = ''
  fetch.disabled = save.disabled = false
  fetch.textContent = '获取模型'
  const refresh = () => {
    revision++
    choices = []
    models.replaceChildren()
    hint.textContent = ''
    clear.hidden = !retain
    key.placeholder = retain ? '密钥已保存，留空沿用' : '本地服务可留空'
  }
  refresh()
  const mark = () => {
    for (const btn of models.children) btn.ariaPressed = String(btn.title === model.value)
  }
  model.oninput = mark
  const populate = names => {
    choices = names
    modelOptions(models,model.value,names,name => { model.value = name; mark() })
  }
  populate(available)
  base.oninput = () => {
    key.value = ''
    retain = settings.hasKey && base.value.trim() === settings.base
    refresh()
  }
  clear.onclick = () => {
    retain = false
    key.value = ''
    refresh()
    key.focus()
  }
  key.oninput = refresh
  const connection = () => ({
    base:base.value.trim(),
    ...(key.value.trim() || !retain ? {key:key.value.trim()} : {}),
  })
  fetch.onclick = async () => {
    if (!base.reportValidity()) return
    const version = ++revision
    hint.textContent = ''
    fetch.disabled = true
    fetch.textContent = '获取中…'
    try {
      const names = await request('ai.models',connection())
      if (version !== revision || dialog.onclose !== closed || !dialog.open) return
      if (!names.includes(model.value)) model.value = names[0] ?? ''
      populate(names)
      hint.classList.toggle('error', !names.length)
      hint.textContent = names.length ? `已获取 ${names.length} 个模型。` : '没有找到模型，请手动输入模型名称。'
    } catch (error) {
      if (version !== revision || dialog.onclose !== closed || !dialog.open) return
      hint.classList.add('error')
      hint.textContent = detail(error)
    } finally {
      if (dialog.onclose === closed) {
        fetch.disabled = false
        fetch.textContent = '获取模型'
      }
    }
  }
  form.onsubmit = async event => {
    event.preventDefault()
    if (saving) return
    if (!model.value.trim()) { model.focus(); return }
    saving = true
    revision++
    for (const el of form.elements) el.disabled = true
    try {
      const updated = await changeConnection({...connection(), model:model.value.trim()})
      if (!updated) return
      available = choices
      onSave(updated)
      dialog.close()
    } catch (error) {
      hint.classList.add('error')
      hint.textContent = detail(error)
    } finally {
      saving = false
      for (const el of form.elements) el.disabled = false
    }
  }
  function closed() {
    // A queued close event can arrive after the same dialog has reopened.
    if (dialog.open) return
    revision++
    key.value = ''
    role('composer').focus()
  }
  dialog.oncancel = e => { if (saving) e.preventDefault() }
  dialog.onclose = closed
  dialog.showModal()
  if (settings.model) model.focus()
  else base.focus()
}
