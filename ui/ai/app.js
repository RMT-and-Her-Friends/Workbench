import {finishWrites,historyReader,historySearch} from '../workbench-state.js'
import {h} from '../dom.js'
import {initUpdates} from '../updates.js'
import {initExtensions} from '../views/extensions.js'
import {request, runtimeEvents, exit} from '../protocol.js'
import {find, role, detail, tool, glyph, notify, editSettings, pickModel, confirmAction, reviewAction} from './controls.js'
import {markdown} from './markdown.js'
import {draftBook} from './drafts.js'
import {initMacros, leaveMacros, suspendMacros, flushMacros, saveForUpdate, macrosSaved, macroCommandState, reviewPlugin, checkTools} from '../macro/app.js'
import {guardRecordingExit,recordingActive} from '../macro/record.js'
import {side,revealGroup,dismissOverlay,overlayOpen} from '../views/sidebars.js'
import {createCommands} from '../commands.js'
import {initTools, switchDraftTools, startTools, selectedTools, selectedPlugins, pendingRevocation, toolControls, updateStep, interruptSteps, toolTrace} from './tools.js'

const main = find('main'), thread = find('.thread'), messages = find('.messages'), nav = find('nav')
const composer = role('composer'), search = role('search'), scroll = role('scroll')
const jobs = new Map(), writes = new Map(), unsaved = new Set(), deleting = new Set()
const drafts = draftBook({uuid,report:notify})
let composing = drafts.open()
const editingPrompts = new WeakSet()
const chatTasks = {
  jobs,
  stop,
  open(id) {
    const chat = chats.find(item => item.id === id)
    if (!chat || deleting.has(chat)) return notify('对话正在删除或已移除。')
    search.value = ''
    dismissOverlay()
    show(chat)
    historyList()
    bottom()
    const card = messages.lastElementChild?.querySelector('.permission')
    if (card) {
      card.tabIndex = -1
      card.focus({preventScroll:true})
      card.scrollIntoView({block:'center'})
    }
  }
}
let chats = [], active = null, settings, closing = false, follow = true

function uuid() {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 15) | 64
  bytes[8] = (bytes[8] & 63) | 128
  return [...bytes].map((n,i) => ([4,6,8,10].includes(i) ? '-' : '') + n.toString(16).padStart(2,'0')).join('')
}

const preparing = new Set(), dispatches = new Set()
function save(chat) {
  if (deleting.has(chat) || failedDeletes.has(chat)) return
  return enqueue(chat,async () => {
    try {
      // Keep the published answer until a retry succeeds. If a tool ran,
      // also preserve its trace across interruption or restart.
      const job = jobs.get(chat)
      const record = job?.retry && job.reply.steps?.length
        ? {...chat,messages:[...chat.messages,job.reply]} : chat
      const receipt = await request('ai.put',record)
      chat.revision = receipt.revision
      if (!deleting.has(chat)) unsaved.delete(chat)
    } catch (error) {
      unsaved.add(chat)
      notify(detail(error))
    }
  })
}

// A delete owns the same queue tail as puts, including while awaiting stop
// or checking an uncertain receipt. Other conversations are independent.
const failedDeletes = new WeakSet()
function enqueue(chat,operation) {
  const prior = writes.get(chat)
  const pending = (prior ? prior.then(operation) : operation()).finally(() => {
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

function draftTitle(item) {
  return item.text.slice(0,96).trim().replace(/\s+/g,' ') || '空白草稿'
}

function draftRow(item) {
  const title = draftTitle(item)
  const btn = h('button','chat-item',h('span','',title))
  btn.dataset.role = 'draft-item'
  btn.title = title
  btn.onclick = () => show(null,item)
  if (composing === item) {
    btn.classList.add('active')
    if (!document.body.matches('.macro-mode,.extension-mode')) btn.ariaCurrent = 'true'
  }
  const remove = tool('trash','删除草稿',() => confirmAction({
    title:'删除草稿？',description:'「'+draftTitle(item)+'」将从本机删除，无法恢复。',
    label:'删除',action:'confirm-delete-draft',accept:() => {
      if (closing) return
      drafts.edit(item,'')
      if (composing === item) {
        composing = drafts.open()
        switchDraftTools(composing)
        composer.value = ''
        resize()
        composer.focus()
      }
      historyList()
    }
  }))
  remove.dataset.role = 'delete-draft'
  return h('div','draft-row',btn,remove)
}

function historyList(retry = false) {
  const query = search.value.trim().toLowerCase()
  filter.search(query,retry)
  const results = chats.filter(filter.matches)
  const start = new Date()
  start.setHours(0,0,0,0)
  const today = +start, yesterday = start.setDate(start.getDate()-1), week = start.setDate(start.getDate()-6)
  const rows = document.createDocumentFragment()
  const pendingDrafts = drafts.list(query)
  if (pendingDrafts.length) rows.append(h('h3','','新对话草稿'),...pendingDrafts.map(draftRow))
  const allToday = results.length && results.at(-1).updated >= today
  let section
  for (const chat of results) {
    const label = query ? '搜索结果' : chat.updated >= today ? '今天' : chat.updated >= yesterday ? '昨天' :
      chat.updated >= week ? '最近 7 天' : '更早'
    if ((query || !allToday || pendingDrafts.length) && section !== label) rows.append(h('h3','',section = label))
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
    else if (drafts.has(chat)) btn.append(h('small','draft-badge','草稿'))
    rows.append(btn)
  }
  if (filter.status === 'searching') {
    rows.append(h('p','','正在搜索对话正文…'))
  } else if (filter.status === 'failed' || filter.status === 'partial') {
    const label = filter.status === 'partial' ? '有 '+filter.skipped+' 条对话无法读取，结果不完整。' :
      results.length ? '正文搜索失败，仅显示本地匹配。' : '正文搜索失败。'
    const button = h('button','chat-item','重试搜索')
    button.dataset.role = 'retry-search'
    button.onclick = () => historyList(true)
    rows.append(h('p','',label),button)
  } else if (!results.length && !pendingDrafts.length) {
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
  role('send').disabled = preparing.has(active) || deleting.has(active) || !composer.value.trim() || !settings
  role('delete-chat').hidden = role('rename').hidden = !active
  role('rename').disabled = deleting.has(active) || preparing.has(active)
  role('delete-chat').disabled = preparing.has(active)
  role('rename').firstElementChild.textContent = active?.title ?? ''
  const picker = role('model-picker')
  picker.querySelector('span').textContent = settings?.model || '配置模型'
  picker.title = settings?.model ? settings.model + '\n' + settings.base : '连接模型服务'
  composer.placeholder = deleting.has(active) ? '正在核对删除，暂时无法发送' : !settings?.model ?
    '输入问题，发送前请先配置 AI 模型' : active ? '继续对话' : '输入消息，向 AI 提问'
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
  if (message.interrupted) {
    const old = message.interrupted
    const archive = h('details','interrupted-answer',
      h('summary','','中断前的回答 · 仅本机'),
      h('small','',[old.model,old.error || (old.status === 'error' ? '生成失败' : '已中断')].filter(Boolean).join(' · ')),
      h('pre','',old.content || '中断前没有生成正文。'))
    row.append(archive)
  }
  if (status === 'streaming') {
    const waiting = message.steps?.some(s => ['queued','approval','running'].includes(s.state))
    if (!content && !waiting) body.append(h('span','thinking',trace ? '正在整理结果…' : '正在思考…'))
    else body.classList.add('streaming')
    return row
  }
  if (status === 'error' || status === 'stopped') {
    const note = h('div','status '+status,error || (status === 'stopped' ? '已停止生成' : '生成失败'))
    note.dataset.role = 'message-status'
    row.append(note,h('small','','这条未完成的回复不会加入后续上下文。'))
  }
  const actions = h('div','actions')
  if (content) actions.append(tool('copy','复制回复',async () => {
    try { await navigator.clipboard.writeText(content); notify('已复制回复') }
    catch { notify('复制失败，请选中文字后手动复制。') }
  }))
  const prompt = last && active.messages.findLast(item => item.role === 'user')
  if (prompt) {
    if (message.steps?.length || status === 'error' || status === 'stopped') {
      const question = prompt.content
      const edit = tool('pen','重新编辑提问',() => {
        composer.focus()
        if (composer.value && composer.value !== question) return notify('已保留草稿。清空输入框后可重新编辑原提问。')
        editingPrompts.add(message)
        composer.value = question
        composer.oninput()
      })
      edit.dataset.role = 'edit-prompt'
      actions.append(edit)
      if (status !== 'done' && message.steps?.some(step => step.state === 'success')) {
        const recover = h('button','recover-tools','仅整理已有结果')
        recover.dataset.role = 'recover-tools'
        recover.onclick = () => send(false,true)
        actions.append(recover)
      }
    }
    if (!message.steps?.length && active.messages.at(-2)?.role === 'user') {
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
  const job = jobs.get(active)
  const list = job?.retry ? [...active.messages,job.reply] : active?.messages ?? []
  messages.replaceChildren(...list.map((message,i) => renderMessage(message,i === list.length-1)))
  historyList()
  resize()
}

function show(chat = null, item = drafts.open(chat)) {
  runtimeEvents.dispatchEvent(new Event('workspace'))
  leaveMacros()
  if (active === chat && chat) { resize(); composer.focus(); return }
  drafts.flush()
  active = chat
  composing = item
  if (!chat) switchDraftTools(item)
  composer.value = item.text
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

function toolSummary(message) {
  return message.steps.map(({seq,name,state,output}) => {
    const result = state === 'success' ? '已成功'+(output ? ' · '+output : '') :
      state === 'denied' ? '已拒绝' : state === 'error' ? '报错，效果需核实' : '已中断，效果需核实'
    return seq+'. '+name+'　'+result
  }).join('\n')
}

function confirmHistory(preview) {
  const {base,model,questions,answers,kind,tools,skill,summary} = preview
  const target = model+' · '+base
  if (kind === 'summary') return reviewAction('将这次工具摘要发给新服务？',
    '接收方为 '+target+'。仅发送下方的原提问和工具摘要，不会调用工具，也不会授权后续发送整段历史。',
    [['include','仅发送以下内容','primary']],summary)
  const ask = kind === 'ask'
  const scope = '历史包含 '+questions+' 条提问、'+answers+' 条回复'+(ask ? '，另附本轮新问题。' : '，不含待重新生成的回复。')
  const options = ask ? [['fresh','只发新问题','primary']] : []
  options.push(['include','带历史继续',ask?'':'primary'])
  return reviewAction('确认对话历史的接收方',
    '当前连接已更改，或无法核实原服务。\n接收方为 '+target+'\n'+scope+
    (skill?'本轮包含所选技能的说明。':'')+(tools?'模型可申请使用 '+tools+' 个工具。':'')+
    '\n带历史继续后，此对话的后续追问将发往该连接。'+(ask?'只发新问题会另建对话，保留原对话。':''),options)
}

async function send(retry = false, recoveryOnly = false) {
  const owner = active
  if (preparing.has(owner)) return
  preparing.add(owner)
  controls()
  try { await sendTurn(retry,recoveryOnly) }
  catch (error) { notify(detail(error)) }
  finally { preparing.delete(owner); controls() }
}

async function sendTurn(retry, recoveryOnly) {
  const content = composer.value.trim()
  if (closing || deleting.has(active) || jobs.has(active) || (!retry && !recoveryOnly && !content)) return
  if (retry && (!active || active.messages.at(-1)?.steps?.length)) return
  if (!settings?.model) return configure()
  // Do not consume the draft or create a generation until the host has
  // acknowledged the selection change. Revalidate the UI after the wait.
  const owner = active, profile = settings, draft = composer.value, item = composing
  const unchanged = () => !closing && active === owner && composing === item && profile === settings &&
    draft === composer.value && !deleting.has(owner) && !jobs.has(owner)
  const pending = pendingRevocation(owner)
  if (pending && (!await pending || !unchanged())) return
  while (writes.has(owner)) {
    await writes.get(owner)
    if (!unchanged()) return
  }
  if (unsaved.has(owner)) {
    await save(owner)
    if (unsaved.has(owner) || !unchanged()) return
  }
  const previous = active?.messages.at(-1)
  let summary
  if (!retry && previous?.steps?.length) {
    const chat = active, profile = settings, draft = composer.value
    const same = content === chat.messages.findLast(m => m.role === 'user')?.content
    const interrupted = previous.status !== 'done'
    const completed = previous.steps.some(step => step.state === 'success')
    if (recoveryOnly || same || editingPrompts.has(previous) || (interrupted && completed)) {
      const preview = toolSummary(previous)
      const choices = []
      if (!recoveryOnly) choices.push(['resend-tools',selectedTools(chat).length ? '仍带工具发送' : '按纯文字发送','danger'])
      if (interrupted && completed && (same || recoveryOnly)) choices.push(['summarize-tools','仅整理结果','primary'])
      const warning = recoveryOnly ? '仅发送原提问和下列摘要，不调用工具。' :
        '再次发送可能重复执行已完成的操作。'+(choices.length > 1 ? '仅整理结果只发送原提问和下列摘要，不调用工具。' : '')
      const choice = await reviewAction('核对上次工具执行记录',warning+'\n接收方为 '+profile.model+' · '+profile.base,choices,preview)
      if (!choice || closing || chat !== active || profile !== settings || draft !== composer.value ||
          jobs.has(chat) || deleting.has(chat) || previous !== chat.messages.at(-1)) return
      if (choice === 'summarize-tools') {
        summary = preview
        retry = true
      }
    }
  } else if (recoveryOnly) return
  if (!unchanged()) return
  const kind = summary ? 'summary' : retry ? 'retry' : 'ask'
  const tools = summary ? [] : selectedTools(owner)
  const turn = {id:uuid(),chatId:owner?.id ?? uuid(),forkId:uuid(),revision:owner?.revision,
    kind,content:retry?'':content,tools,base:profile.base,model:profile.model,updated:Date.now()}
  const current = () => unchanged() && owner?.revision === turn.revision &&
    !writes.has(owner) && !unsaved.has(owner) && !pendingRevocation(owner) &&
    (summary || JSON.stringify(tools) === JSON.stringify(selectedTools(owner)))
  const {ticket,preview} = await request('ai.prepare',turn)
  let dispatched = false
  try {
    if (!current()) return
    const decision = preview ? await confirmHistory(preview) : 'send'
    if (!decision) return
    if (!current()) return notify('对话或发送选项已变化，请重新发送。')
    history.cancel()
    const fresh = decision === 'fresh'
    const creating = !owner || fresh
    const chat = creating ? {id:fresh?turn.forkId:turn.chatId,created:turn.updated,messages:[]} : owner
    // The host persists this turn and acknowledges it before releasing model events.
    const dispatch = request('ai.generate',{...turn,ticket,decision})
    dispatched = true
    dispatches.add(dispatch)
    try {
      const receipt = await dispatch
      chat.revision = receipt.revision
      chat.title = receipt.title
    } catch (error) {
      if (error.code === 'hostTimeout' || error.code === 'disconnected') {
        await request('ai.stop',{id:turn.id}).catch(()=>{})
        return notify('未能确认生成已启动，已请求停止。草稿已保留，请核对历史后再试。')
      }
      throw error
    } finally { dispatches.delete(dispatch) }
    if (previous) editingPrompts.delete(previous)
    if (creating) startTools(chat,owner)
    failedDeletes.delete(chat)
    if (!retry) chat.messages.push({role:'user',content})
    const reply = {role:'assistant',content:'',status:'streaming',model:profile.model}
    const job = {chat,reply,retry,id:turn.id,lastSaved:turn.updated,base:profile.base,plugins:selectedPlugins(tools)}
    if (summary) job.recoveredSteps = previous.steps
    jobs.set(chat,job)
    chatTasks.update(job)
    if (!retry) chat.messages.push(reply)
    chat.updated = turn.updated
    chats = [chat,...chats.filter(row => row !== chat)]
    const consume = !retry || (summary && !recoveryOnly)
    if (consume && item.text === draft) drafts.edit(item,'')
    if (active !== owner || composing !== item || composer.value !== draft) return historyList()
    if (consume) composer.value = ''
    active = chat
    if (creating) composing = drafts.open(chat)
    search.value = ''
    nav.scrollTop = 0
    follow = true
    render()
    composer.focus()
  } finally {
    if (!dispatched) request('ai.discard',{ticket}).catch(()=>{})
  }
}

function finish(job,status,error) {
  if (!job || jobs.get(job.chat) !== job) return
  cancelAnimationFrame(job.frame)
  job.approval = null
  interruptSteps(job.reply)
  if (job.publishing) return
  job.reply.status = status
  if (error) job.reply.error = error
  if (job.recoveredSteps && status === 'done' && !job.cancelled && job.reply.content.trim()) {
    const {chat,reply} = job
    reply.steps = job.recoveredSteps
    // Serialize with title edits and deletion. Only publish the new answer
    // once the host has atomically saved it together with the old text.
    job.publishing = enqueue(chat,async () => {
      try {
        const receipt = await request('ai.put',{...chat,messages:[...chat.messages.slice(0,-1),reply]})
        chat.revision = receipt.revision
        reply.interrupted = receipt.interrupted
        chat.messages.splice(-1,1,reply)
        unsaved.delete(chat)
      } catch (e) {
        status = 'error'
        reply.error = '未能确认整理结果已保存，请核对本地历史。'+detail(e)
        notify(reply.error)
      }
      jobs.delete(chat)
      chatTasks.finish(job,status)
      if (chat === active) render()
      else historyList()
      return true
    })
    return
  }
  jobs.delete(job.chat)
  chatTasks.finish(job,status)
  if (job.retry) {
    if (status === 'done' && !job.cancelled && job.reply.content.trim()) {
      job.chat.messages.splice(-1,1,job.reply)
    } else {
      if (job.reply.steps?.length) {
        if (status === 'done') job.reply.status = 'stopped'
        job.chat.messages.push(job.reply)
      }
      notify((error || '重新生成未完成。') + '已保留原回复。')
    }
  }
  if (deleting.has(job.chat)) unsaved.add(job.chat)
  else save(job.chat)
  if (job.chat === active) {
    if (job.retry) return render()
    messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
    controls()
    if (follow) bottom()
  }
  historyList()
}

function stop(chat) {
  const job = jobs.get(chat)
  if (!job) return true
  if (job.publishing) return job.publishing
  if (job.stopping) return job.stopping
  job.cancelled = true
  job.stopping = request('ai.stop',{id:job.id}).then(() => {
    finish(job,'stopped')
    return true
  }, error => {
    if (jobs.get(chat) !== job) return true
    job.stopping = null
    chatTasks.update(job)
    if (chat === active) controls()
    notify('未能确认停止，任务可能仍在运行，请重试。'+(error.detail || ''))
    return false
  })
  if (chat === active) controls()
  chatTasks.update(job)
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
  if (wasPending !== !!job.approval) {
    chatTasks.update(job)
    historyList()
  }
  if (ticket || (['success','denied','error'].includes(step.state) && step.seq === job.reply.steps.length)) save(job.chat)
  if (job.chat !== active) return
  messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
  if (follow) bottom()
})
runtimeEvents.addEventListener('ai.delta',({detail:{id,text}}) => {
  const job = running(id)
  if (!job) return
  job.reply.content += text
  if (!job.retry && Date.now() - job.lastSaved > 2000 && !writes.has(job.chat)) {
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
    if (closing || deleting.has(chat)) return
    failedDeletes.delete(chat)
    chat.title = name
    chatTasks.rename(chat)
    controls()
    historyList()
    save(chat)
  }})
}
role('delete-chat').onclick = () => {
  const chat = active
  if (closing || (deleting.has(chat) && writes.has(chat))) return
  confirmAction({title:'删除对话？', description:`「${chat.title}」及其所有消息将从本机删除，无法恢复。`,
    label:'删除', action:'confirm-delete', accept:() => {
      if (closing) return
      deleting.add(chat)
      if (active === chat) controls()
      const stopped = stop(chat)
      return enqueue(chat,async () => {
        if (!await stopped) {
          deleting.delete(chat)
          if (active === chat) controls()
          return
        }
        try {
          await request('ai.delete',{id:chat.id})
        } catch (error) {
          // The host services history after delete on the same FIFO. A
          // partial listing cannot prove absence, so keep edits blocked.
          const listing = await request('ai.history').catch(() => null)
          if (listing?.chats?.some(item => item.id === chat.id)) {
            deleting.delete(chat)
            failedDeletes.add(chat)
            if (active === chat) controls()
            notify('对话仍在本机，删除失败。'+detail(error))
            return
          }
          if (!Array.isArray(listing?.chats) || listing.warning) {
            notify('无法核对删除结果。已暂停编辑此对话，请重试删除或重新打开工作台。')
            return
          }
        }
        chats = chats.filter(item => item !== chat)
        chatTasks.remove(chat.id)
        drafts.edit(drafts.open(chat),'')
        if (active === chat) show()
        unsaved.delete(chat)
        deleting.delete(chat)
        historyList()
      })
    }})
}

const sidebar = role('sidebar-toggle')
side.addEventListener('layoutchange',()=>{if(settings&&!document.body.classList.contains('macro-mode'))resize()})
initUpdates({review:name=>reviewPlugin(name,jobs),checkTools,notify,restart:async ticket=>{
  if(closing||jobs.size||dispatches.size)throw new Error('请等待对话任务完成后再升级。')
  document.activeElement?.blur()
  if(recordingActive())throw new Error("请先结束录制任务。")
  document.body.inert=true
  try{
    const saved=await finishWrites({flushMacros:saveForUpdate,macrosSaved,flushDrafts:drafts.flush,writes,unsaved,deleting,save,exit:()=>{}})
    if(!saved)throw new Error('仍有未保存的修改，请保存后再升级。')
    await request('updates.restart',{ticket,confirmed:true})
  }finally{
    document.body.inert=false
  }
}})
const commands = createCommands()
const extensions=initExtensions({suspendMacros,resize,commands})
const loadMacros = initMacros({uuid,isClosing:()=>closing,chatTasks,commands})
function collapse(hidden) {
  document.body.classList.toggle('collapsed',hidden)
  sidebar.ariaExpanded = String(!hidden)
  sidebar.ariaLabel = sidebar.title = hidden ? '展开侧栏' : '收起侧栏'
  resize()
}
commands.bind('sidebar.toggle',sidebar,() => collapse(!document.body.classList.contains('collapsed')))
commands.bind('chat.new',role('new-chat'),() => {
  search.value = ''
  if (!active && composing.text) {
    revealGroup('recent-toggle')
    nav.scrollTop = 0
  }
  show()
})
role('new-chat-compact').onclick = () => commands.execute('chat.new')
commands.bind('settings.open',role('settings'),() => configure())
role('model-picker').onclick = () => configure(true)
commands.bind('chat.stop',role('stop'),() => stop(active))
commands.bind('chat.send',role('send'),() => send())
commands.register('chat.search',() => {
  collapse(false)
  search.focus()
  search.select()
})
commands.register('chat.leaveSearch',() => {
  search.value = ''
  historyList()
  const target = document.body.classList.contains('macro-mode') ? find('#macro-workspace') :
    document.body.classList.contains('extension-mode') ? sidebar : composer
  target.focus({preventScroll:true})
})
commands.register('chat.searchAgain',() => historyList(true))
commands.register('side.close',dismissOverlay)
commands.register('tools.leave',() => {
  const field = role('chat-tool-search')
  field.value = ''
  field.dispatchEvent(new Event('input'))
  composer.focus()
})
commands.listen(area => ({...area==='editor' && macroCommandState(),overlay:overlayOpen()}))
search.onfocus = () => revealGroup('recent-toggle')
search.oninput = () => { revealGroup('recent-toggle'); historyList(true) }
composer.oninput = () => {
  if (!composer.value) editingPrompts.delete(active?.messages.at(-1))
  history.cancel()
  const hadText = !!composing.text
  drafts.edit(composing,composer.value)
  if (hadText !== !!composer.value || search.value) historyList()
  else if (!active && composer.value) {
    const btn = nav.querySelector('[data-role=draft-item].active')
    if (btn) btn.title = btn.firstElementChild.textContent = draftTitle(composing)
  }
  resize()
}
const suggestions = find('.suggestions'), prompts = [...suggestions.children]
const welcome = find('.welcome h1'), greeting = welcome.textContent
for (const btn of prompts) btn.onclick = () => {
  composer.value = btn.dataset.prompt + (composer.value ? '\n' + composer.value : '')
  composer.oninput()
  composer.focus()
}
const fileInput = find('input[type=file]')
role('insert').onclick = () => fileInput.click()
fileInput.onchange = async () => {
  const file = fileInput.files[0], owner = composing
  fileInput.value = ''
  if (!file) return
  if (file.size > 256*1024) return notify('请选择 256 KB 以内的文本文件。')
  try {
    const text = new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer())
    if (text.includes('\0')) throw new Error()
    if (closing || owner !== composing) return notify('对话已切换，请重新选择文件。')
    composer.setRangeText('\n' + file.name + '\n' + text + '\n',composer.selectionStart,composer.selectionEnd,'end')
    composer.oninput()
    composer.focus()
  } catch { notify('无法读取文件，请选择 UTF-8 文本。') }
}

window.rmtClose = window.rmtRequestClose = async () => {
  if (closing) return
  if (guardRecordingExit(window.rmtRequestClose)) {
    window.rmtPost('close:prompt')
    return
  }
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
    await Promise.allSettled([...dispatches])
    const stopped = await Promise.all([...jobs.keys()].map(stop))
    if (stopped.includes(false)) return
    exiting = await finishWrites({flushMacros,macrosSaved,flushDrafts:drafts.flush,writes,unsaved,deleting,save,exit})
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
  confirmAction({title:deleting.size ? '无法确认对话是否已删除' : '部分内容未能保存',
    description:deleting.size ? '可以取消并重试删除。仍然退出会丢失未保存的修改。' : '退出会丢失未保存的修改。可以取消并检查本地存储空间。',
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
request('updates.handshake',{api:3,requires:['tools.catalog','ai.history','ai.read','ai.search','macro.references.v2','macro.presets.byId','ai.delivery','tools.sourcePolicy']}).then(info => {
  if (info?.warning) notify(info.warning)
  loadMacros()
  const catalog = request('tools.catalog').then(data => {
    initTools(data)
    toolControls(active,jobs.has(active))
  }).catch(error => notify(detail(error)))
  return Promise.all([catalog,openChats()])
}).then(() => { document.documentElement.dataset.ready = 'true' })
  .catch(error => notify(detail(error)))
