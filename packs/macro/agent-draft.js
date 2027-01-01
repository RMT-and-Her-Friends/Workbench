import {h} from '../../sdk/core.js'
import {button,dialog} from './steps.js'
import {archivePlan,archiveBinding} from './agent-archive.js'

function field(role,title,placeholder,maxLength,type='text'){
  const input=h('input')
  Object.assign(input,{type,placeholder,maxLength,autocomplete:'off',spellcheck:false})
  input.dataset.role='agent-'+role
  return {input,label:h('label','',title,input)}
}

async function modelPlan(api,params,signal){
  const prepared=await api.call('macroPreview',params,{signal})
  const ticket=prepared?.review?.ticket
  if(!ticket)throw Error(prepared?.error||'未取得外发预览，请重新核对。')
  try{
    signal.throwIfAborted()
    // Only the prepared ticket can cross the native disclosure review.
    return await api.call('macroSend',{ticket},{signal})
  }catch(error){
    await api.call('macroCancel',{ticket}).catch(()=>{})
    throw error
  }
}

export function draftArchive({api,catalog,save}){
  const prompt=field('prompt','归档需求','每天 20:00 把下载目录的文件归档',160)
  const local=button('agent-local','本机生成草稿',()=>generate(false),'idea')
  local.className='primary'
  const endpoint=field('endpoint','接收地址','https://…/v1/chat/completions',160)
  const model=field('model','模型名称','Chat Completions 模型',100)
  const key=field('key','本次密钥（可选）','仅用作本次请求的鉴权头',2048,'password')
  endpoint.input.oninput=model.input.oninput=()=>{key.input.value=''}
  const send=button('agent-send','核对并发送需求',()=>generate(true))
  const external=h('details','',h('summary','','使用外部模型'),
    h('div','agent-grid',h('p','','仅发送上面的需求、模型名和固定的归档说明。请勿在需求中填写密钥、私有日志或目录。模型服务可能收费。'),
      endpoint.label,model.label,key.label,h('div','ma-buttons',send)))
  external.dataset.role='agent-external'
  external.hidden=!['macroPreview','macroSend','macroCancel'].every(op=>api.supports(op))
  const setup=h('div','agent-grid',prompt.label,
    h('p','','支持手动或每天定时归档。目录稍后在本机填写。提供方 · '+api.providerName),
    h('div','ma-buttons',local),external)
  const name=field('name','新宏名称','归档',60)
  const time=field('time','每天启动时刻','HH:mm，留空为手动',5)
  const from=field('from','来源目录（path）','D:\\下载',1024)
  const to=field('to','归档目录（destination）','D:\\归档',1024)
  const dependency=h('p'),source=h('p'),effective=h('div','agent-effective')
  const preview=h('div','agent-grid',h('strong','','步骤 1　归档目录中的文件'),dependency,
    h('p','','移动本层支持的数据文件，跳过子目录，不覆盖同名文件。执行中断时已移动的文件不会回滚。'),
    h('div','agent-pair',name.label,time.label),source,from.label,to.label,effective,
    h('p','','另存到宏库根目录，不授予信任、不执行。需要定时时，请另行核对授权并启用触发器。'))
  preview.dataset.role='agent-preview'
  preview.hidden=true
  const status=h('p','ma-warning')
  status.dataset.role='agent-status'
  status.setAttribute('aria-live','polite')
  const discard=button('agent-discard','放弃',()=>d.close())
  const back=button('agent-back','修改需求',()=>{
    status.textContent=''
    preview.hidden=commit.hidden=back.hidden=true
    setup.hidden=false
    prompt.input.focus()
  })
  const commit=button('agent-save','另存为新宏',async()=>{
    if(!binding||busy)return
    busy=true
    d.inert=true
    try{
      await save({name:name.input.value,time:time.input.value,from:from.input.value,to:to.input.value},binding)
      d.close()
    }catch(error){
      status.textContent=error.detail||error.message
    }finally{busy=d.inert=false}
  })
  commit.className='primary'
  commit.hidden=back.hidden=true
  const body=h('div','ma-preview agent-draft',setup,preview,status,h('div','ma-buttons',discard,back,commit))
  const d=dialog('Agent 起草宏',body)
  const controller=new AbortController()
  let binding,busy=false
  d.addEventListener('cancel',preventSaveExit)
  function preventSaveExit(event){if(d.inert)event.preventDefault()}
  d.addEventListener('close',cleanup)
  function cleanup(){
    // The shared dialog may already have reopened before a queued close arrives.
    if(d.open&&d.contains(body))return
    d.removeEventListener('close',cleanup)
    controller.abort()
    d.removeEventListener('cancel',preventSaveExit)
    key.input.value=''
    body.remove()
  }
  prompt.input.focus()

  async function generate(remote){
    if(busy)return
    const text=prompt.input.value.trim()
    if(!text){status.textContent='请先描述归档需求。';return}
    const {signal}=controller
    busy=setup.inert=true
    status.textContent=remote?'请核对本次外发，确认后等待模型回复。':'正在核对归档工具…'
    try{
      const result=remote?await modelPlan(api,{prompt:text,endpoint:endpoint.input.value.trim(),
        model:model.input.value.trim(),key:key.input.value},signal):await api.call('macroDraft',{prompt:text},{signal})
      if(result?.error)throw Error(result.error)
      const plan=archivePlan(result?.plan)
      if(!d.open||!d.contains(body)||signal.aborted)return
      const snapshot=await catalog(true)
      if(!d.open||!d.contains(body)||signal.aborted)return
      name.input.value=plan.name
      time.input.value=plan.time
      const origin=remote?'模型建议':'本机建议'
      function explain(){
        source.textContent='名称来自'+(name.input.value===plan.name?origin:'手动修改')+'，触发方式来自'+
          (time.input.value===plan.time?origin:'手动修改')+'。目录取本步手填值。'
        effective.replaceChildren(h('strong','','参数有效值 · 本机'),
          h('div','','移出　'+(from.input.value||'待填写')),h('div','','移入　'+(to.input.value||'待填写')),
          h('div','','触发　'+(time.input.value?'每天 '+time.input.value+'（未启用）':'手动')))
      }
      preview.oninput=explain
      explain()
      status.textContent=''
      dependency.textContent='依赖　rmt-files / files / archive_files'
      binding=null
      try{
        binding=archiveBinding(snapshot)
        dependency.textContent+=' · '+binding.version+' · 本机写入'
      }catch(error){status.textContent=error.message}
      commit.disabled=!binding
      setup.hidden=true
      preview.hidden=commit.hidden=back.hidden=false
      from.input.focus()
    }catch(error){
      status.textContent=error.detail||error.message||'未生成草稿，请重试或手动编辑。'
    }finally{
      key.input.value=''
      busy=setup.inert=false
    }
  }
}
