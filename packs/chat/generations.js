// A stream is addressed by generation id, while the editor has at most one
// generation per conversation. Keep publishing answers visible but stop
// accepting stream events as soon as the first terminal message arrives.
export function interruptSteps(message) {
  for (const step of message.steps ?? []) {
    if (['queued','running','approval'].includes(step.state)) step.state = 'stopped'
  }
}

export function generations({request,writer,deleting,notify,selectedPlugins,trace,view}) {
  const active = new Map(), streams = new Map()
  const jobs = {
    get:chat=>active.get(chat), has:chat=>active.has(chat), get size(){ return active.size },
    values:()=>active.values()
  }
  function add(job) {
    if (!job.id || streams.has(job.id) || active.has(job.chat)) throw Error('对话已有运行实例。')
    active.set(job.chat,job)
    streams.set(job.id,job)
    return job
  }
  function begin(chat,turn,previous) {
    const retry = turn.kind !== 'ask'
    const reply = {role:'assistant',content:'',status:'streaming',model:turn.model}
    const job = add({chat,reply,retry,id:turn.id,lastSaved:turn.updated,base:turn.base,
      plugins:selectedPlugins(turn.tools)})
    if (turn.kind === 'summary') job.recoveredSteps = previous.steps
    if (!retry) chat.messages.push({role:'user',content:turn.content},reply)
    chat.updated = turn.updated
    return job
  }
  function restore(chat,stream) {
    if (!chat || stream.chat?.id !== chat.id || !stream.id || active.has(chat) || streams.has(stream.id)) return
    const retry = stream.kind === 'retry' || stream.kind === 'summary'
    const last = stream.chat.messages?.at(-1)
    if (last?.role !== 'assistant' || !Array.isArray(stream.steps) || typeof stream.text !== 'string' ||
        (stream.kind === 'summary' && !last.steps?.length)) throw Error('对话快照不完整，请重新读取。')
    const reply = retry ? {role:'assistant',model:stream.model,status:'streaming'} : last
    const job = add({id:stream.id,chat,reply,retry,round:stream.round,base:stream.base,
      plugins:selectedPlugins(stream.tools??[]),lastSaved:Date.now()})
    Object.assign(chat,stream.chat)
    if (stream.kind === 'summary') job.recoveredSteps = last.steps
    reply.content = stream.text
    if (stream.steps.length) reply.steps = stream.steps
    if (stream.approval) updateStep(job,stream.approval)
    if (stream.done) done({...stream.done,id:job.id})
    return job
  }
  function updateStep(job,{step,ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,
    preview,receipt,question,sessionPreview}) {
    const reply = job.reply
    reply.steps ??= []
    if (!Number.isSafeInteger(step?.seq) || step.seq < 1 || step.seq > reply.steps.length+1) return false
    if (sessionPreview) job.sessionPreview = sessionPreview
    // Only the final response goes into later turns. A model may stream
    // an introduction before it decides to request a tool.
    if (step.round !== job.round) {
      job.round = step.round
      reply.content = ''
    }
    reply.steps[step.seq-1] = step
    const external = trace?.(reply,step,receipt)
    if (ticket) job.approval = {seq:step.seq,ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,question,external}
    else if (job.approval?.seq === step.seq) job.approval = null
    job.toolActive = ['queued','running'].includes(step.state)
    return true
  }
  function tool(data) {
    const job = streams.get(data.id)
    if (!job) return
    const pending = !!job.approval
    if (!updateStep(job,data)) return
    const {ticket,step} = data
    if (ticket || (['success','denied','error'].includes(step.state) && step.seq === job.reply.steps.length)) writer.save(job.chat)
    view.tool?.(job,pending !== !!job.approval)
  }
  function delta({id,text}) {
    const job = streams.get(id)
    if (!job || typeof text !== 'string') return
    job.reply.content += text
    if (!job.retry && Date.now() - job.lastSaved > 2000 && !writer.saving(job.chat)) {
      job.lastSaved = Date.now()
      writer.save(job.chat)
    }
    view.delta?.(job)
  }
  function finish(job,status,error) {
    if (!job || streams.get(job.id) !== job) return
    streams.delete(job.id)
    job.approval = null
    job.stopping = null
    delete job.sessionPreview
    const {chat,reply} = job
    interruptSteps(reply)
    reply.status = status
    if (error) reply.error = error
    const replace = status === 'done' && !job.cancelled && !!reply.content.trim()
    if (job.recoveredSteps && replace && !deleting.has(chat)) {
      reply.steps = job.recoveredSteps
      // The old answer remains visible until the write is confirmed. A
      // later status query may publish it after this job has already left.
      job.publishing = writer.publish(chat,reply,original=>{
        reply.interrupted = original
        chat.messages.splice(-1,1,reply)
        if (!active.has(chat)) view.published?.(chat)
      }).finally(()=>{
        active.delete(chat)
        view.finished?.(job)
      })
      return
    }
    active.delete(chat)
    if (job.retry) {
      if (replace && !job.recoveredSteps) chat.messages.splice(-1,1,reply)
      else {
        if (reply.steps?.length) {
          if (status === 'done') reply.status = 'stopped'
          chat.messages.push(reply)
        }
        if (!deleting.has(chat)) notify((error || '重新生成未完成。') + '已保留原回复。')
      }
    }
    if (deleting.has(chat)) writer.dirty(chat)
    else writer.save(chat)
    view.finished?.(job)
  }
  function stop(chat) {
    const job = active.get(chat)
    if (!job) return true
    if (job.publishing) return job.publishing
    if (job.stopping) return job.stopping
    job.cancelled = true
    job.stopping = request('ai.stop',{id:job.id}).then(receipt => {
      if (streams.get(job.id) !== job) return true
      if (receipt?.settled) job.cancelled = false
      else finish(job,'stopped')
      return true
    }, error => {
      if (streams.get(job.id) !== job) return true
      job.stopping = null
      view.controls?.(chat)
      notify('未能确认停止，任务可能仍在运行，请重试。'+(error.detail || ''))
      return false
    })
    view.controls?.(chat)
    return job.stopping
  }
  // A settled stop can precede the last event. Once deletion is confirmed,
  // a delayed event must never enqueue another save for the removed row.
  function forget(chat) {
    const job = active.get(chat)
    if (!job) return
    streams.delete(job.id)
    active.delete(chat)
    job.approval = null
    delete job.sessionPreview
  }
  function done({id,stopped,error}) {
    finish(streams.get(id),stopped ? 'stopped' : error ? 'error' : 'done',error)
  }
  return {jobs,begin,restore,tool,delta,done,stop,forget,
    stopAll:async()=>!(await Promise.all([...active.keys()].map(stop))).includes(false),
    interrupted:id=>done({id,error:'模型服务已断开，本次生成中断。'})}
}
