import {reviewAction} from './review.js'
import * as keymap from './shortcuts.js'
import {historyReader,historySearch} from './history.js'
import {h} from '../../sdk/core.js'
import {request,runtimeEvents,listen} from './bridge.js'
import {chatExecutor} from './task-provider.js'
import {find,role,detail,tool,glyph,notify,confirmAction,side,revealGroup,dismissOverlay,sideContext} from '../../sdk/workspace.js'
import {editSettings,pickModel} from './settings.js'
import {attachToolPicker,switchDraftTools,startTools,selectedTools,selectedPlugins,pendingRevocation,toolControls,planTurn,consumeSkills} from './tools.js'
import {traceReceipt,toolTrace} from './trace.js'
import {interruptSteps} from './generations.js'
import {markdown} from './markdown.js'
import {draftBook} from './drafts.js'
import {conversationSession} from './conversation-session.js'

export async function activate(ctx){
  const provider=await ctx.services.discover('ai',1)
  ctx.signal.throwIfAborted()
  if(!provider)throw Error('对话服务已变化，请重新打开工作区。')
  ctx.workspace.bindKeys(keymap)
  const {uuid,commands,collapse}=ctx.workspace
  const taskService=ctx.tasks
  ctx.onDispose(attachToolPicker(provider))
  role('model-picker').append(glyph('down'))
  role('rename').append(glyph('pen'))
  const main = find('main'), thread = find('.thread'), messages = find('.messages'), nav = find('nav')
  const composer = role('composer'), search = role('search'), scroll = role('scroll')
  const drafts = draftBook({uuid,report:notify})
  let composing = drafts.open()
  const chatTasks = chatExecutor(taskService,{
    interrupted(id) { session.interrupted(id) },
    open(id) {
      const chat = chats.find(item => item.id === id)
      if (!chat || deleting.has(chat)) return notify('对话正在删除或已移除。')
      search.value = ''
      dismissOverlay()
      selectChat(chat)
      historyList()
      bottom()
      const card = messages.lastElementChild?.querySelector('.permission')
      if (card) card.tabIndex = -1
      ctx.views.reveal(card ?? composer,{block:'center'})
    }
  })
  let historyComplete=false
  let chats = [], active = null, settings, closing = false, follow = true

  const frames = new WeakMap()
  const source=provider.providerName+'@'+provider.provider
  const session = conversationSession({source,
    request,uuid,drafts,notify,detail,reviewAction,confirmHistory,trace:traceReceipt,
    selection:()=>({owner:active,item:composing,profile:settings,draft:composer.value,closing}),
    tools:{selectedTools,selectedPlugins,startTools,pendingRevocation,planTurn,consumeSkills},
    view:{
      configure,history:historyList,dispatch:()=>history.cancel(),
      controls:chat=>{if (chat===active) controls()},
      published:chat=>{if (chat===active) render()},
      admitted({chat,owner,item,draft,consume,creating,edited}) {
        chats = [chat,...chats.filter(row => row !== chat)]
        if (active !== owner || composing !== item || composer.value !== draft || (creating && edited)) return historyList()
        if (consume) composer.value = ''
        active = chat
        if (creating) composing = drafts.open(chat)
        search.value = ''
        nav.scrollTop = 0
        follow = true
        render()
        composer.focus()
      },
      removed(chat) {
        chats = chats.filter(item => item !== chat)
        chatTasks.remove(chat.id)
        if (active === chat) show()
        historyList()
      },
      finished(job) {
        cancelAnimationFrame(frames.get(job))
        frames.delete(job)
        if (job.chat === active) {
          if (job.retry || job.chat.messages.at(-1)!==job.reply) return render()
          messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
          controls()
          if (follow) bottom()
        }
        historyList()
      },
      tool(job,approvalChanged) {
        if (approvalChanged) historyList()
        if (job.chat !== active) return
        messages.lastElementChild.replaceWith(renderMessage(job.reply,true))
        if (follow) bottom()
      },
      delta(job) {
        if (job.chat !== active || frames.has(job)) return
        frames.set(job,requestAnimationFrame(() => {
          frames.delete(job)
          if (job.chat !== active || jobs.get(active)!==job || job.publishing) return
          const body = messages.lastElementChild.querySelector('.answer')
          body.replaceChildren(markdown(job.reply.content))
          body.classList.add('streaming')
          if (follow) bottom()
        }))
      }
    }
  })
  const {jobs,stop,send,writer,save,flush,editingPrompts,deleting,preparing}=session

  const history = historyReader({
    request, interruptSteps, selected:(chat,item) => { if (!closing && chats.includes(chat)) show(chat,drafts.open(chat,item)) },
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
    btn.onclick = () => {
      if(item.key.startsWith('chat.'))notify('原对话已不在列表中，本次作为新对话草稿打开。')
      show(null,item)
    }
    if (composing === item) {
      btn.classList.add('active')
      if (!document.body.matches('.extension-mode')) btn.ariaCurrent = 'true'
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
    const versions=new Map()
    for(const item of drafts.snapshot()){
      if(!item.key.startsWith('chat.'))continue
      const id=item.key.split('.')[1]
      if(!versions.has(id))versions.set(id,[])
      versions.get(id).push(item)
    }
    const match=item=>!query||item.text.toLowerCase().includes(query)
    const results = chats.filter(chat=>filter.matches(chat)||versions.get(chat.id)?.some(match))
    const start = new Date()
    start.setHours(0,0,0,0)
    const today = +start, yesterday = start.setDate(start.getDate()-1), week = start.setDate(start.getDate()-6)
    const rows = document.createDocumentFragment()
    const pendingDrafts = drafts.list(query)
    // 完整列表中已经没有原对话时，保留追问供用户手动作为新草稿打开。
    if(historyComplete){
      const known=new Set(chats.map(chat=>chat.id))
      for(const [id,items] of versions)if(!known.has(id))pendingDrafts.push(...items.filter(match))
    }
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
        if (!document.body.matches('.extension-mode')) btn.ariaCurrent = 'true'
      }
      if (jobs.get(chat)?.approval) btn.append(h('small','approval-badge','待确认'))
      else if (jobs.has(chat)) btn.append(h('i','pulse'))
      else if (writer.unresolved(chat)) btn.append(h('small','draft-badge','待保存'))
      else if (versions.has(chat.id)) btn.append(h('small','draft-badge','草稿'))
      rows.append(btn)
      const copies=versions.get(chat.id)??[]
      if(copies.length>1||query||(active===chat&&copies.length&&!copies.includes(composing))){
        for(const item of copies.filter(match).sort((a,b)=>b.updated-a.updated)){
          const choice=h('button','chat-item',h('small','draft-badge','草稿'),h('span','',draftTitle(item)))
          choice.dataset.role='chat-draft'
          choice.title=new Date(item.updated).toLocaleString()+' · '+draftTitle(item)
          if(composing===item)choice.classList.add('active')
          choice.onclick=()=>history.open(chat,item)
          rows.append(choice)
        }
      }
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
    toolControls(active,busy||preparing.has(active))
    const stopButton = role('stop')
    stopButton.hidden = !busy
    stopButton.disabled = !!job?.stopping
    stopButton.title = stopButton.ariaLabel = job?.stopping ? '正在停止生成…' : '停止生成 (Esc)'
    role('send').hidden = busy
    role('send').disabled = preparing.has(active) || deleting.has(active) || !composer.value.trim() || !settings
    role('delete-chat').hidden = role('rename').hidden = !active
    const check = role('check-save')
    check.hidden = !writer.unresolved(active) || deleting.has(active)
    check.textContent = writer.conflicted(active) ? '处理冲突' : '核对保存'
    check.disabled = busy || preparing.has(active) || writer.saving(active)
    role('rename').disabled = busy || deleting.has(active) || preparing.has(active)
    role('delete-chat').disabled = preparing.has(active)
    role('rename').firstElementChild.textContent = active?.title ?? ''
    const picker = role('model-picker')
    picker.querySelector('span').textContent = settings?.model || '配置模型'
    picker.title = settings?.model ? settings.model + '\n' + settings.base : '连接模型服务'
    composer.placeholder = !settings ? '可先填写草稿，读取对话后再发送' : deleting.has(active) ? '正在核对删除，暂时无法发送' : !settings?.model ?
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
      try { await globalThis.workspaceClipboard.writeText(content); notify('已复制回复') }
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

  function selectChat(chat, item = drafts.open(chat)) {
    runtimeEvents.dispatchEvent(new Event('workspace'))
    sideContext('chat')
    if (active === chat && chat && composing===item) return resize()
    drafts.flush()
    active = chat
    composing = item
    if (!chat) switchDraftTools(item)
    composer.value = item.text
    follow = true
    render()
  }

  function show(chat = null, item) {
    selectChat(chat,item)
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

  runtimeEvents.addEventListener('catalog',({detail}) => {
    if (settings) toolControls(active,jobs.has(active)||preparing.has(active))
  })
  runtimeEvents.addEventListener('ai.tool',({detail})=>session.tool(detail))
  runtimeEvents.addEventListener('ai.delta',({detail})=>session.delta(detail))
  runtimeEvents.addEventListener('ai.done',({detail})=>session.done(detail))

  role('check-save').onclick = () => {
    const chat = active
    if (!chat || jobs.has(chat) || closing || deleting.has(chat)) return
    if (!writer.conflicted(chat)) {
      session.retrySave(chat)
      return save(chat)
    }
    confirmAction({title:'保留本地修改并读取磁盘版本？',
      description:'将本地对话全文和未确认的修改复制到系统剪贴板，然后读取磁盘版本。复制失败或内容再次变化时会保留当前编辑。',
      label:'复制并重新读取',action:'confirm-reload-chat',async accept(){
        if (closing || active!==chat || jobs.has(chat)) return
        if (!await writer.recover(chat,copy=>ctx.workspace.clipboard.writeText(JSON.stringify(copy,null,2)))) return
        for(const message of chat.messages){
          if(message.status==='streaming')message.status='stopped'
          interruptSteps(message)
        }
        chatTasks.rename(chat)
        if(chat===active)render()
        else historyList()
      }})
  }

  role('rename').onclick = () => {
    const chat = active
    if (deleting.has(chat)||jobs.has(chat)||preparing.has(chat)) return
    confirmAction({title:'重命名对话', value:chat.title, label:'保存', action:'confirm-rename', accept:name => {
      if (closing || deleting.has(chat)||jobs.has(chat)||preparing.has(chat)) return
      session.retrySave(chat)
      chat.title = name
      chatTasks.rename(chat)
      controls()
      historyList()
      save(chat)
    }})
  }
  role('delete-chat').onclick = () => {
    const chat = active
    if (closing || (deleting.has(chat) && writer.saving(chat))) return
    confirmAction({title:'删除对话？', description:`「${chat.title}」及其所有消息将从本机删除，无法恢复。`,
      label:'删除', action:'confirm-delete', accept:()=>session.remove(chat)})
  }

  const sidebar = role('sidebar-toggle')
  listen(side,'layoutchange',()=>{if(settings)resize()})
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
    const target = document.body.matches('.extension-mode') ? sidebar : composer
    target.focus({preventScroll:true})
  })
  commands.register('chat.searchAgain',() => historyList(true))
  commands.register('tools.leave',() => {
    const field = role('chat-tool-search')
    field.value = ''
    field.dispatchEvent(new Event('input'))
    composer.focus()
  })
  search.onfocus = () => revealGroup('recent-toggle')
  search.oninput = () => { revealGroup('recent-toggle'); historyList(true) }
  composer.oninput = () => {
    if (!composer.value) editingPrompts.delete(active?.messages.at(-1))
    history.cancel()
    const hadText = !!composing.text
    drafts.edit(composing,composer.value)
    if (hadText !== !!composer.value || search.value || (active&&drafts.versions(active).length>1)) historyList()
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
  const fileInput = find('.composer input[type=file]')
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
  // Initialize local navigation and the draft before any service I/O.
  // Hydration must not select a different draft, clear typed text or move focus.
  sideContext('chat')
  switchDraftTools(composing)
  composer.disabled=false
  const coldControls=[search,role('settings'),role('model-picker')]
  for(const control of coldControls)control.disabled=true
  suggestions.replaceChildren()
  welcome.textContent='正在读取对话…'
  historyList()
  resize()
  async function openChats() {
    try {
      const data = await request('ai.history')
      const streams=await request('ai.streams')
      if(ctx.signal.aborted)return
      await drafts.reconcile(source,params=>request('ai.writeStatus',params))
      if(ctx.signal.aborted)return
      settings = data.settings
      chats = data.chats
      historyComplete=!data.warning
      for(const stream of streams){
        const chat=chats.find(c=>c.id===stream.chat.id)
        session.restore(chat,stream)
      }
      welcome.textContent = greeting
      suggestions.replaceChildren(...prompts)
      for(const control of coldControls)control.disabled=false
      historyList()
      resize()
      if (data.warning) notify(data.warning)
    } catch (error) {
      if(ctx.signal.aborted)return
      welcome.textContent = '暂时无法读取对话，仍可编辑草稿'
      const retry = tool('reload','重新加载',() => {
        retry.disabled = true
        openChats()
      })
      suggestions.replaceChildren(h('p','',detail(error)),retry)
      notify(detail(error))
    }

  }

  ctx.workspace.register({
    resize,
    recovery:()=>({drafts:drafts.snapshot(),unsaved:writer.recovery()}),
    review:plugin=>({running:[...jobs.values()].filter(job=>job.plugins.has(plugin)).map(job=>'对话已选择相关工具 · '+job.chat.title+' · '+job.id)}),
    prepareDisable:session.prepareDisable,
    stop(){
      closing=true
      history.cancel()
      return session.stopAll()
    },
    resume(){closing=false},
    flush,
    saved:()=>drafts.saved()&&writer.saved()&&!deleting.size,
    failure:()=>deleting.size?'无法确认对话是否已删除':undefined
  })
  ctx.onDispose(()=>{
    closing=true
    history.cancel()
    drafts.flush()
    main.classList.add('empty')
    welcome.textContent=greeting
  })
  ctx.workspace.initialize(openChats)
}
