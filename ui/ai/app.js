import {finishWrites,historyReader,historySearch} from '../workbench-state.js'
import {h} from '../dom.js'
import {initUpdates} from '../updates.js'
import {initExtensions} from '../views/extensions.js'
import {request, runtimeEvents, exit} from '../protocol.js'
import {find, role, detail, tool, glyph, notify, editSettings, pickModel, confirmAction} from './controls.js'
import {markdown} from './markdown.js'
import {initMacros, leaveMacros, suspendMacros, flushMacros, macrosSaved, macroKeys} from '../macro/app.js'
import {side,revealGroup,dismissOverlay} from '../views/sidebars.js'
import {initTools, startTools, selectedTools, pendingRevocation, toolControls, updateStep, interruptSteps, toolTrace} from './tools.js'

const main = find('main'), thread = find('.thread'), messages = find('.messages'), nav = find('nav')
const composer = role('composer'), search = role('search'), scroll = role('scroll')
const jobs = new Map(), drafts = new Map(), writes = new Map(), unsaved = new Set(), deleting = new Set()
let chats = [], active = null, settings, closing = false, follow = true

function uuid() {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 15) | 64
  bytes[8] = (bytes[8] & 63) | 128
  return [...bytes].map((n,i) => ([4,6,8,10].includes(i) ? '-' : '') + n.toString(16).padStart(2,'0')).join('')
}

// IPC writes are serialized at send time. A full queue can reject the newest
// write before an earlier disk write replies. Only the latest owns dirty state.
function save(chat) {
  const pending = request('ai.put', chat).then(() => {
    if (writes.get(chat) === pending) unsaved.delete(chat)
  }, error => {
    if (writes.get(chat) !== pending) return
    unsaved.add(chat)
    notify(detail(error))
  }).finally(() => {
    if (writes.get(chat) === pending) writes.delete(chat)
  })
  writes.set(chat,pending)
  return pending
}

const history = historyReader({
  request, interruptSteps, selected:chat => { if (!closing && chats.includes(chat)) show(chat) },
  report:error=>notify(detail(error))
})
const filter = historySearch({request,changed:historyList,report:error=>notify(detail(error))})
runtimeEvents.addEventListener('workspace',history.cancel)
runtimeEvents.addEventListener('open-plugin-page',history.cancel)

function historyList() {
  const query = search.value.trim().toLowerCase()
  filter.search(query)
  const results = chats.filter(filter.matches)
  const start = new Date()
  start.setHours(0,0,0,0)
  const today = +start, yesterday = start.setDate(start.getDate()-1), week = start.setDate(start.getDate()-6)
  const rows = document.createDocumentFragment()
  const allToday = results.length && results.at(-1).updated >= today
  let section
  for (const chat of results) {
    const label = query ? '搜索结果' : chat.updated >= today ? '今天' : chat.updated >= yesterday ? '昨天' :
      chat.updated >= week ? '最近 7 天' : '更早'
    if ((query || !allToday) && section !== label) rows.append(h('h3','',section = label))
    const btn = h('button', 'chat-item', h('span','',chat.title))
    btn.dataset.role = 'chat-item'
    btn.title = chat.title
    btn.onclick = () => history.open(chat)
    if (active === chat) {
      btn.classList.add('active')
      if (!document.body.matches('.macro-mode,.extension-mode')) btn.ariaCurrent = 'true'
    }
    if (jobs.get(chat)?.approval) btn.append(h('small','approval-badge','待确认'))
    else if (jobs.has(chat)) btn.append(h('i','pulse'))
    rows.append(btn)
  }
  if (!results.length) {
    rows.append(h('p','',query ? '没有匹配的对话' : '还没有对话'))
  }
  nav.replaceChildren(rows)
}

function controls() {
  const job = jobs.get(active), busy = !!job
  toolControls(active,busy)
  const stopButton = role('stop')
  stopButton.hidden = !busy
  stopButton.disabled = !!job?.stopping
  stopButton.title = stopButton.ariaLabel = job?.stopping ? '正在停止生成…' : '停止生成 (Esc)'
  role('send').hidden = busy
  role('send').disabled = !composer.value.trim() || !settings
  role('delete-chat').hidden = role('rename').hidden = !active
  role('rename').firstElementChild.textContent = active?.title ?? ''
  const picker = role('model-picker')
  picker.querySelector('span').textContent = settings?.model || '选择模型'
  picker.title = settings?.model ? settings.model + '\n' + settings.base : '连接模型服务'
  composer.placeholder = active ? '继续对话' : '输入消息，向 AI 提问'
}

function resize() {
  composer.style.height = 'auto'
  composer.style.height = Math.max(26,composer.scrollHeight) + 'px'
  controls()
  if (follow) bottom()
}

function bottom() {
  follow = true
  scroll.hidden = true
  thread.scrollTop = thread.scrollHeight
}
scroll.onclick = bottom
thread.onscroll = () => {
  follow = thread.scrollHeight - thread.scrollTop - thread.clientHeight < 60
  scroll.hidden = follow
}

function renderMessage(message, last) {
  const {role:author, content, status, model, error} = message
  const row = h('article',author)
  row.dataset.role = 'message'
  row.dataset.author = author
  if (author === 'user') {
    row.append(h('div','bubble',content))
    return row
  }
  const body = h('div','answer', markdown(content))
  row.append(h('div','source',glyph('logo'),h('span','',model || 'AI')))
  const trace = toolTrace(message,jobs.get(active))
  if (trace) row.append(trace)
  row.append(body)
  if (status === 'streaming') {
    const waiting = message.steps?.some(s => ['queued','approval','running'].includes(s.state))
    if (!content && !waiting) body.append(h('span','thinking',trace ? '正在整理结果…' : '正在思考…'))
    else body.classList.add('streaming')
    return row
  }
  if (status === 'error' || status === 'stopped') {
    const note = h('div','status '+status,error || (status === 'stopped' ? '已停止生成' : '生成失败'))
    note.dataset.role = 'message-status'
    row.append(note)
  }
  const actions = h('div','actions')
  if (content) actions.append(tool('copy','复制回复',async () => {
    try { await navigator.clipboard.writeText(content); notify('已复制回复') }
    catch { notify('复制失败，请选中文字后手动复制。') }
  }))
  if (last && active.messages.at(-2)?.role === 'user') {
    if (message.steps?.length) {
      const question = active.messages.at(-2).content
      const edit = tool('pen','重新编辑提问',() => {
        composer.focus()
        if (composer.value && composer.value !== question) return notify('已保留草稿。清空输入框后可重新编辑原提问。')
        composer.value = question
        resize()
      })
      edit.dataset.role = 'edit-prompt'
      actions.append(edit)
    } else {
      const retry = tool('reload','重新生成',() => send(true))
      retry.dataset.role = 'retry'
      actions.append(retry)
    }
  }
  row.append(actions)
  return row
}

function render() {
  main.classList.toggle('empty',!active)
  messages.replaceChildren(...(active?.messages ?? []).map((message,i,list) => renderMessage(message,i === list.length-1)))
  historyList()
  resize()
}

function show(chat = null) {
  runtimeEvents.dispatchEvent(new Event('workspace'))
  leaveMacros()
  if (active === chat && chat) { resize(); composer.focus(); return }
  if (composer.value) drafts.set(active,composer.value)
  else drafts.delete(active)
  active = chat
  composer.value = drafts.get(active) ?? ''
  follow = true
  render()
  composer.focus()
}

function configure(choose = false) {
  if (!settings || find('dialog[open]')) return
  const open = choose ? pickModel : editSettings
  open(settings,updated => {
    settings = updated
    controls()
  })
}

function send(retry = false) {
  const content = composer.value.trim()
  if (closing || deleting.has(active) || jobs.has(active) || (!retry && !content)) return
  if (retry && (!active || active.messages.at(-1)?.steps?.length)) return
  if (!settings?.model) return configure()
  // Do not consume the draft or create a generation until the host has
  // acknowledged the selection change. Revalidate the UI after the wait.
  const pending = pendingRevocation(active)
  if (pending) {
    const owner = active, profile = settings, draft = composer.value
    return pending.then(ok => {
      if (ok && active === owner && settings === profile && composer.value === draft) send(retry)
    })
  }
  history.cancel()
  const now = Date.now()
  if (!active) {
    drafts.delete(null)
    const title = Array.from(content.replace(/\s+/g,' ')).slice(0,48).join('')
    active = {id:uuid(),title,created:now,updated:now,messages:[]}
    startTools(active)
  }
  const chat = active
  if (retry) chat.messages.pop()
  else {
    chat.messages.push({role:'user',content})
    drafts.delete(chat)
    composer.value = ''
  }
  const turns = chat.messages.filter(m => m.role === 'user' || (m.content.trim() && (!m.status || m.status === 'done')))
    .map(({role,content}) => ({role,content}))
  const reply = {role:'assistant',content:'',status:'streaming',model:settings.model}
  const job = {chat, reply, id:uuid(), lastSaved:now, base:settings.base}
  jobs.set(chat,job)
  chat.messages.push(reply)
  chat.updated = now
  chats = [chat,...chats.filter(item => item !== chat)]
  search.value = ''
  nav.scrollTop = 0
  follow = true
  save(chat)
  request('ai.generate',{id:job.id,chatId:chat.id,tools:selectedTools(chat),base:settings.base,model:settings.model,messages:turns})
    .catch(error => {
      if (jobs.get(chat) !== job) return
      if (error.code === 'hostTimeout' || error.code === 'disconnected') return stop(chat)
      finish(job, 'error', detail(error))
    })
  render()
  composer.focus()
}

function finish(job,status,error) {
  if (!job || jobs.get(job.chat) !== job) return
  cancelAnimationFrame(job.frame)
  job.approval = null
  interruptSteps(job.reply)
  jobs.delete(job.chat)
  job.reply.status = status
  if (error) job.reply.error = error
  save(job.chat)
  if (job.chat === active) {
    messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
    controls()
    if (follow) bottom()
  }
  historyList()
}

function stop(chat) {
  const job = jobs.get(chat)
  if (!job) return true
  if (job.stopping) return job.stopping
  job.stopping = request('ai.stop',{id:job.id}).then(() => {
    finish(job,'stopped')
    return true
  }, error => {
    if (jobs.get(chat) !== job) return true
    job.stopping = null
    if (chat === active) controls()
    notify('未能确认停止，任务可能仍在运行，请重试。'+(error.detail || ''))
    return false
  })
  if (chat === active) controls()
  return job.stopping
}

function running(id) {
  return [...jobs.values()].find(job => job.id === id)
}
runtimeEvents.addEventListener('ai.tools',({detail}) => {
  initTools(detail)
  if (settings) toolControls(active,jobs.has(active))
})
runtimeEvents.addEventListener('ai.tool',({detail:{id,step,ticket,...transient}}) => {
  const job = running(id)
  if (!job) return
  const wasPending = !!job.approval
  updateStep(job,step,ticket,transient)
  if (wasPending !== !!job.approval) historyList()
  if (ticket || (['success','denied','error'].includes(step.state) && step.seq === job.reply.steps.length)) save(job.chat)
  if (job.chat !== active) return
  messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
  if (follow) bottom()
})
runtimeEvents.addEventListener('ai.delta',({detail:{id,text}}) => {
  const job = running(id)
  if (!job) return
  job.reply.content += text
  if (Date.now() - job.lastSaved > 2000 && !writes.has(job.chat)) {
    job.lastSaved = Date.now()
    save(job.chat)
  }
  if (job.chat !== active || job.frame) return
  job.frame = requestAnimationFrame(() => {
    job.frame = null
    if (job.chat !== active) return
    const body = messages.lastElementChild.querySelector('.answer')
    body.replaceChildren(markdown(job.reply.content))
    body.classList.add('streaming')
    if (follow) bottom()
  })
})
runtimeEvents.addEventListener('ai.done',({detail:{id,error,stopped}}) => {
  finish(running(id),stopped ? 'stopped' : error ? 'error' : 'done',error)
})

role('rename').onclick = () => {
  const chat = active
  if (deleting.has(chat)) return
  confirmAction({title:'重命名对话', value:chat.title, label:'保存', action:'confirm-rename', accept:name => {
    chat.title = name
    controls()
    historyList()
    save(chat)
  }})
}
role('delete-chat').onclick = () => {
  const chat = active
  if (deleting.has(chat)) return
  confirmAction({title:'删除对话？', description:`「${chat.title}」及其所有消息将从本机删除，无法恢复。`,
    label:'删除', action:'confirm-delete', accept:async () => {
      deleting.add(chat)
      try {
        if (!await stop(chat)) return
        await request('ai.delete',{id:chat.id})
        chats = chats.filter(item => item !== chat)
        if (active === chat) show()
        drafts.delete(chat)
        writes.delete(chat)
        unsaved.delete(chat)
        historyList()
      } catch (error) { notify(detail(error)) }
      finally { deleting.delete(chat) }
    }})
}

const sidebar = role('sidebar-toggle')
side.addEventListener('layoutchange',()=>{if(settings&&!document.body.classList.contains('macro-mode'))resize()})
initUpdates()
const extensions=initExtensions({suspendMacros,resize})
const loadMacros = initMacros({uuid,isClosing:()=>closing})
function collapse(hidden) {
  document.body.classList.toggle('collapsed',hidden)
  sidebar.ariaExpanded = String(!hidden)
  sidebar.ariaLabel = sidebar.title = hidden ? '展开侧栏' : '收起侧栏'
  resize()
}
sidebar.onclick = () => collapse(!document.body.classList.contains('collapsed'))
role('new-chat').onclick = role('new-chat-compact').onclick = () => {
  search.value = ''
  show()
}
role('settings').onclick = () => configure()
role('model-picker').onclick = () => configure(true)
role('stop').onclick = () => stop(active)
role('send').onclick = () => send()
search.onfocus = () => revealGroup('recent-toggle')
search.oninput = () => { revealGroup('recent-toggle'); historyList() }
composer.oninput = () => { history.cancel(); resize() }
composer.onkeydown = e => {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
    e.preventDefault()
    if (!e.repeat) send()
  }
}
document.onkeydown = e => {
  if (closing) return
  if(!e.isComposing&&extensions.key(e))return
  if (!e.isComposing && macroKeys(e)) return
  if (e.isComposing || find('dialog[open],.picker,#tool-menu:popover-open') || !settings) return
  if (e.key === 'Escape') {
    if (dismissOverlay()) return
    if (document.activeElement === search) { search.value = ''; historyList(); composer.focus() }
    else stop(active)
    return
  }
  if (!(e.metaKey || e.ctrlKey) || e.altKey) return
  switch (e.key.toLowerCase()) {
    case 'n': role('new-chat').click(); break
    case 'k': collapse(false); search.focus(); search.select(); break
    case 'b': sidebar.click(); break
    case ',': configure(); break
    default: return
  }
  e.preventDefault()
}
const suggestions = find('.suggestions'), prompts = [...suggestions.children]
const welcome = find('.welcome h1'), greeting = welcome.textContent
for (const btn of prompts) btn.onclick = () => {
  composer.value = btn.dataset.prompt + (composer.value ? '\n' + composer.value : '')
  resize()
  composer.focus()
}
const fileInput = find('input[type=file]')
role('insert').onclick = () => fileInput.click()
fileInput.onchange = async () => {
  const file = fileInput.files[0], chat = active
  fileInput.value = ''
  if (!file) return
  if (file.size > 256*1024) return notify('请选择 256 KB 以内的文本文件。')
  try {
    const text = new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer())
    if (text.includes('\0')) throw new Error()
    if (chat !== active) return notify('对话已切换，请重新选择文件。')
    composer.setRangeText('\n' + file.name + '\n' + text + '\n',composer.selectionStart,composer.selectionEnd,'end')
    resize()
    composer.focus()
  } catch { notify('无法读取文件，请选择 UTF-8 文本。') }
}

window.rmtClose = window.rmtRequestClose = async () => {
  if (closing) return
  document.activeElement?.blur()
  closing = true
  history.cancel()
  window.rmtPost('close:pending')
  const dialogs = [...document.querySelectorAll('dialog[open]')].filter(el => !el.inert)
  const freeze = value => {
    document.body.inert = value
    for (const dialog of dialogs) dialog.inert = value
  }
  freeze(true)
  let exiting = false
  try {
    extensions.stop()
    const stopped = await Promise.all([...jobs.keys()].map(stop))
    if (stopped.includes(false)) return
    exiting = await finishWrites({flushMacros,macrosSaved,writes,unsaved,save,exit})
    if (exiting) return
  } catch (error) {
    notify(detail(error))
  } finally {
    if (!exiting) {
      closing = false
      freeze(false)
      window.rmtPost('close:prompt')
    }
  }
  find('dialog[open]')?.close()
  confirmAction({title:'部分内容未能保存',description:'退出会丢失未保存的修改。可以取消并检查本地存储空间。',
    label:'仍然退出',action:'exit',accept:exit})
}

async function openChats() {
  try {
    const data = await request('ai.history')
    settings = data.settings
    chats = data.chats
    welcome.textContent = greeting
    suggestions.replaceChildren(...prompts)
    composer.disabled = false
    if (document.body.matches('.macro-mode,.extension-mode')) {
      historyList()
      controls()
    } else show()
    if (data.warning) notify(data.warning)
  } catch (error) {
    composer.disabled = true
    welcome.textContent = '无法打开对话'
    const retry = tool('reload','重新加载',() => {
      retry.disabled = true
      openChats()
    })
    suggestions.replaceChildren(h('p','',detail(error)),retry)
    notify(detail(error))
  }
}
// Confirm the initialized shell once, before queuing any storage reads.
collapse(window.innerWidth < 800)
request('updates.ready').then(info => {
  if (info?.warning) notify(info.warning)
}).catch(error => notify(detail(error)))
loadMacros()
const catalog = request('tools.catalog').then(data => {
  initTools(data)
  toolControls(active,jobs.has(active))
}).catch(error => notify(detail(error)))
Promise.all([catalog,openChats()]).then(() => { document.documentElement.dataset.ready = 'true' })
