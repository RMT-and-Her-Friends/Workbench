import {generations} from './generations.js'
import {conversationWrites} from './conversation-writes.js'

// Selection is read again after each asynchronous decision. A receipt belongs
// to the draft and destination admitted at dispatch, even if focus has moved.
export function conversationSession({source,request,uuid,drafts,selection,tools,notify,detail,
  reviewAction,confirmHistory,trace,view={}}) {
  const {selectedTools,selectedPlugins,startTools,pendingRevocation,planTurn,consumeSkills} = tools
  const deleting = new Set(), editingPrompts = new WeakSet()
  const preparing = new Set(), dispatches = new Set()
  const failedDeletes = new WeakSet()
  const writer = conversationWrites({
    request,uuid,report:error=>notify(detail(error)),
    blocked:chat=>deleting.has(chat)||failedDeletes.has(chat),
    changed(chat,dirtyChanged){
      view.controls?.(chat)
      if(dirtyChanged)view.history?.()
    },
    record:chat=>chat
  })
  const {save}=writer

  const live = generations({request,writer,deleting,notify,selectedPlugins,trace,view})
  const {jobs,stop} = live

  function toolSummary(message) {
    return message.steps.map(({seq,name,state,output}) => {
      const result = state === 'success' ? '已成功'+(output ? ' · '+output : '') :
        state === 'denied' ? '已拒绝' : state === 'error' ? '报错，效果需核实' : '已中断，效果需核实'
      return seq+'. '+name+'　'+result
    }).join('\n')
  }

  async function send(retry = false, recoveryOnly = false) {
    const start = selection()
    const {owner} = start
    if (preparing.has(owner)) return
    preparing.add(owner)
    view.controls?.(owner)
    try { await sendTurn(start,retry,recoveryOnly) }
    catch (error) { notify(detail(error)) }
    finally { preparing.delete(owner); view.controls?.(owner) }
  }

  async function sendTurn({owner,profile,draft,item,closing},retry,recoveryOnly) {
    const draftVersion = item.version
    const content = draft.trim()
    if (closing || deleting.has(owner) || jobs.has(owner) || (!retry && !recoveryOnly && !content)) return
    if (retry && (!owner || owner.messages.at(-1)?.steps?.length)) return
    if(!retry&&item.submission){
      const choice=await reviewAction('上次发送结果待核对','再次发送可能产生重复回答或工具操作。请先查看对话记录。',[['send-again','仍要重新发送','danger']])
      if(choice!=='send-again'||selection().item!==item||item.version!==draftVersion)return
    }
    if (!profile?.model) return view.configure?.()
    const unchanged = () => {
      const next = selection()
      return !next.closing && next.owner === owner && next.item === item && next.profile === profile &&
        draft === next.draft && item.version === draftVersion && !deleting.has(owner) && !jobs.has(owner)
    }
    const pending = pendingRevocation(owner)
    if (pending && (!await pending || !unchanged())) return
    if (!await writer.ready(owner) || !unchanged()) return
    const previous = owner?.messages.at(-1)
    let summary
    if (!retry && previous?.steps?.length) {
      const chat = owner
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
        if (!choice || !unchanged() || previous !== chat.messages.at(-1)) return
        if (choice === 'summarize-tools') {
          summary = preview
          retry = true
        }
      }
    } else if (recoveryOnly) return
    if (!unchanged()) return
    const kind = summary ? 'summary' : retry ? 'retry' : 'ask'
    const plan = planTurn(owner,kind)
    const turn = {id:uuid(),chatId:owner?.id ?? uuid(),forkId:uuid(),revision:owner?.revision,
      kind,content:retry?'':content,...plan,base:profile.base,model:profile.model,updated:Date.now()}
    const current = () => unchanged() && owner?.revision === turn.revision &&
      !writer.saving(owner) && !writer.unresolved(owner) && !pendingRevocation(owner) &&
      JSON.stringify(plan) === JSON.stringify(planTurn(owner,kind))
    const {ticket,preview} = await request('ai.prepare',turn)
    let dispatched = false
    try {
      if (!current()) return
      const decision = preview ? await confirmHistory(preview) : 'send'
      if (!decision) return
      if (!current()) return notify('对话或发送选项已变化，请重新发送。')
      view.dispatch?.()
      const fresh = decision === 'fresh'
      const creating = !owner || fresh
      const chat = creating ? {id:fresh?turn.forkId:turn.chatId,created:turn.updated,messages:[]} : owner
      if(source&&!retry){
        const submission={provider:source,operationId:turn.id,chatId:chat.id}
        await drafts.track(item,submission)
        if(!current()){
          drafts.untrack(item,submission)
          return
        }
      }
      // The host persists this turn and acknowledges it before releasing model events.
      const dispatch = request('ai.generate',{...turn,ticket,decision,serviceWrites:true},plan.skills?{skills:plan.skills}:undefined)
      dispatched = true
      let resumed = false
      dispatches.add(dispatch)
      try {
        const receipt = await dispatch
        if (typeof receipt?.revision !== 'string' || !receipt.revision || typeof receipt.title !== 'string')
          throw Object.assign(Error('缺少生成回执'),{code:'writeUnknown'})
        chat.revision = receipt.revision
        chat.title = receipt.title
      } catch (error) {
        if (!['writeUnknown','hostTimeout','serviceTimeout','disconnected'].includes(error.code)) throw error
        // 只接续原提交。查不到快照不能推断请求已失败，也不能替用户停止。
        const snapshots = await request('ai.streams').catch(()=>null)
        const stream = Array.isArray(snapshots) && snapshots.find(s=>
          s?.id===turn.id && s.chat?.id===chat.id && s.kind===turn.kind && s.chat.revision)
        if (deleting.has(chat)) return
        if (stream) {
          if (!live.restore(chat,stream)) return
        } else {
          const status = await request('ai.writeStatus',{operationId:turn.id}).catch(()=>null)
          if (status?.state!=='committed' || status.method!=='ai.generate' || status.object!==chat.id)
            return notify('生成结果待核对。已保留草稿，请先查看对话记录，避免重复发送。')
          const disk = await request('ai.read',{id:chat.id}).catch(()=>null)
          if (deleting.has(chat)) return
          if (disk?.id!==chat.id || !disk.revision || !Array.isArray(disk.messages))
            return notify('服务已接纳生成，暂时无法读取对话。已保留草稿，请勿重复发送。')
          Object.assign(chat,disk)
          notify('已核对原提交并读取最新对话。')
        }
        resumed = true
      } finally { dispatches.delete(dispatch) }
      if (previous) editingPrompts.delete(previous)
      consumeSkills(owner??item,plan.skills)
      if (creating) startTools(chat,owner??item)
      failedDeletes.delete(chat)
      if (!resumed) live.begin(chat,turn,previous)
      const edited = item.version !== draftVersion
      const consume = !edited && (!retry || (summary && !recoveryOnly))
      if (consume && item.text === draft) drafts.edit(item,'')
      view.admitted?.({chat,owner,item,draft,consume,creating,edited})
    } finally {
      if (!dispatched) request('ai.discard',{ticket}).catch(()=>{})
    }
  }

  function remove(chat) {
    if (!chat || selection().closing || preparing.has(chat) || (deleting.has(chat) && writer.saving(chat))) return
    deleting.add(chat)
    view.controls?.(chat)
    const stopped = stop(chat)
    return writer.enqueue(chat,async () => {
      if (!await stopped) {
        deleting.delete(chat)
        view.controls?.(chat)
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
          view.controls?.(chat)
          notify('对话仍在本机，删除失败。'+detail(error))
          return
        }
        if (!Array.isArray(listing?.chats) || listing.warning) {
          notify('无法核对删除结果。已暂停编辑此对话，请重试删除或重新打开工作台。')
          return
        }
      }
      drafts.edit(drafts.open(chat),'')
      live.forget(chat)
      writer.forget(chat)
      deleting.delete(chat)
      view.removed?.(chat)
    })
  }
  const flush = () => writer.flush({flushDrafts:drafts.flush,deleting})
  async function prepareDisable() {
    if (dispatches.size || preparing.size || [...jobs.values()].some(job=>job.publishing)) throw new Error('请先完成发送或重试。')
    if (!await flush()) throw new Error('对话尚未保存，请先处理后再停用。')
  }
  async function stopAll() {
    await Promise.allSettled([...dispatches])
    return live.stopAll()
  }
  return {jobs,stop,send,remove,writer,save,flush,prepareDisable,stopAll,
    editingPrompts,deleting,preparing,retrySave:chat=>failedDeletes.delete(chat),
    interrupted:live.interrupted,restore:live.restore,tool:live.tool,delta:live.delta,done:live.done}
}
