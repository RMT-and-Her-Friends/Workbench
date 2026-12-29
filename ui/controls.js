import {h, icon} from './dom.js'

export const find = selector => document.querySelector(selector)
export const role = name => find(`[data-role="${name}"]`)
export const detail = error => error?.detail || '操作未完成，请检查服务或本地存储后重试。'

export {icon as glyph}

export function tool(name,title,action) {
  const el = h('button','',icon(name))
  el.title = el.ariaLabel = title
  el.onclick = action
  return el
}

let notification
export function notify(text) {
  const toast = find('.toast')
  toast.textContent = text
  toast.hidden = false
  clearTimeout(notification)
  notification = setTimeout(() => toast.hidden = true, 4800)
}

for (const el of document.querySelectorAll('[data-icon]')) el.prepend(icon(el.dataset.icon))
for (const el of document.querySelectorAll('[data-dismiss]')) el.onclick = () => el.closest('dialog').close()

export function confirmAction({title, description, value, label, action, accept}) {
  const dialog = find('#action'), input = dialog.querySelector('input'), form = dialog.querySelector('form')
  const submit = dialog.querySelector('.primary')
  dialog.querySelector('h2').textContent = title
  dialog.querySelector('p').textContent = description ?? ''
  input.hidden = input.disabled = value == null
  input.ariaLabel='对话名称'
  input.value = value ?? ''
  input.oninput = () => input.setCustomValidity('')
  input.oninput()
  submit.dataset.role = action
  submit.classList.toggle('danger',value == null)
  submit.textContent = label
  form.onsubmit = event => {
    event.preventDefault()
    const name = input.value.trim()
    if (value != null && (!name || Array.from(name).length > 80)) {
      input.setCustomValidity('请填写 1 到 80 个字符的名称。')
      input.reportValidity()
      return
    }
    dialog.close()
    accept(name)
  }
  dialog.showModal()
  if (value != null) input.select()
}

// A separate modal can sit over Settings without resetting the edited fields.
export function reviewAction(title,description,choices,preview) {
  const cancel = h('button','','取消')
  const footer = h('footer','',cancel)
  const dialog = h('dialog','ai-review',h('h2','',title),h('p','',description),
    preview ? h('pre','',preview) : null,footer)
  dialog.ariaLabel = title
  cancel.autofocus = true
  cancel.onclick = () => dialog.close()
  for (const [action,label,style] of choices) {
    const button = h('button',style,label)
    button.dataset.role = action
    button.onclick = () => dialog.close(action)
    footer.append(button)
  }
  document.body.append(dialog)
  return new Promise(resolve => {
    dialog.onclose = () => {
      dialog.remove()
      resolve(dialog.returnValue)
    }
    dialog.showModal()
  })
}
