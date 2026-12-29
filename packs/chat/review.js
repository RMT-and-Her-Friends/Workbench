import {h} from '../../sdk/core.js'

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
