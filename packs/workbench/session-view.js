import {h,icon} from '../../sdk/platform/dom.js'
import {request} from '../../sdk/platform/protocol.js'

// The handle belongs to a live job. Keep it off saved messages and DOM attributes.
export function sessionButton(job) {
  const button = h('button','session-view',icon('screen'),'查看当前画面')
  button.type = 'button'
  button.onclick = () => show(job.sessionPreview)
  return button
}

function show(id) {
  const refresh = h('button','',icon('reload'),'刷新')
  const close = h('button','','关闭')
  const header = h('div','dialog-title',h('h2','','当前画面'),refresh,close)
  const note = h('p')
  note.setAttribute('aria-live','polite')
  const image = h('img')
  image.alt = '会话画面'
  image.draggable = false
  const dialog = h('dialog','session-picture',header,note,image)
  dialog.setAttribute('aria-label','当前画面')
  async function update() {
    refresh.disabled = true
    image.hidden = true
    note.textContent = '正在读取当前画面…'
    try {
      const result = await request('tools.sessionPreview',{id})
      if (!dialog.open) return
      image.src = 'data:image/png;base64,' + result.image
      await image.decode()
      if (!dialog.open) return
      image.hidden = false
      note.textContent = '画面仅在本机预览。拍摄时间为 ' + new Date().toLocaleTimeString() + '，任务仍按原状态运行。'
    } catch {
      note.textContent = '暂时无法查看。请确认页面已打开且会话仍在运行，然后刷新。'
    } finally { refresh.disabled = false }
  }
  refresh.onclick = update
  close.onclick = () => dialog.close()
  dialog.onclose = () => {
    image.removeAttribute('src')
    dialog.remove()
  }
  document.body.append(dialog)
  dialog.showModal()
  void update()
}
