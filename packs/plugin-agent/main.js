import {meter} from './meter.js'

const $=id=>document.getElementById(id)
function recipient(){
  try{
    const u=new URL($('endpoint').value.trim())
    const local=u.protocol==='http:'&&['localhost','127.0.0.1','[::1]'].includes(u.hostname)
    if((u.protocol==='https:'||local)&&!u.username&&!u.password&&!u.search&&!u.hash)return u.href
  }catch{}
  return ''
}

export async function activate(ctx){
  const draft=await ctx.storage.get('project')??{}
  const status=text=>{$('status').textContent=text}
  const show=()=>{
    $('scope').textContent='接收方 · '+(recipient()||'请填写无凭据和查询参数的 HTTPS 或本机 HTTP 地址')+'   模型 · '+$('model').value+
      (draft.plan?'\n上版 · '+JSON.stringify(draft.plan):'')
    $('consent').checked=false
    if(draft.output){
      $('caption').textContent='要求修改'
      $('generate').textContent='修改并重载'
      $('result').textContent=draft.output
    }
  }
  let saved=Promise.resolve()
  function save(){
    const data={...draft}
    saved=saved.catch(()=>{}).then(()=>ctx.storage.set('project',data))
    saved.catch(()=>status('本地草稿保存失败，请先复制需求。'))
    return saved
  }
  for(const id of ['endpoint','model','prompt','key']){
    const el=$(id)
    if(id!=='key')el.value=draft[id]??''
    el.oninput=()=>{
      if(id==='endpoint')$('key').value=''
      show()
      if(id!=='key'){draft[id]=id==='endpoint'?recipient():el.value;save()}
    }
  }
  show()
  async function service(){
    const api=await ctx.services.discover('pluginagent',1)
    if(api?.providerName!==ctx.id||!['plan','build','stop'].every(op=>api.supports(op)))
      throw Error('无法核对本插件的模型和项目服务，请检查启用状态和权限。')
    return api
  }
  $('stop').onclick=async()=>{
    try{await (await service()).call('stop',{});$('stop').hidden=true;status('试运行已结束。')}
    catch{status('无法确认结束状态，请检查试运行窗口。')}
  }
  $('generate').onclick=async()=>{
    if(!$('consent').checked)return status('请核对接收方、费用和发送范围，再确认本次操作。')
    $('consent').checked=false
    $('form').disabled=true
    try{
      const endpoint=recipient(),model=$('model').value.trim(),prompt=$('prompt').value.trim()
      if(!endpoint||!model||!prompt)throw Error('请填写模型接口、名称和需求。')
      const key=$('key').value
      await save()
      const api=await service()
      status('正在请求显示方案…')
      const reply=await api.call('plan',{endpoint,model,prompt,key,previous:draft.plan??null})
      if(reply.error)throw Error(reply.error)
      const index=(draft.index??-1)+1
      const files=meter(reply.plan,index)
      status('正在保存源码和 ZIP，加载独立工作台…')
      const result=await api.call('build',{files})
      if(result.error)throw Error(result.error)
      const {trial,folder,zip}=result
      const ok=trial?.stage==='已激活'&&trial.plugins?.[0]?.subscriptions>0&&trial.mounts===1
      draft.output='task-meter 1.0.'+index+' · '+(ok?'已激活并订阅任务':'试运行未通过')+
        '\n源码目录 · '+folder+'\n安装包 · '+zip+(trial?.session?'\n试运行 · '+trial.session:'')
      draft.plan=reply.plan
      draft.index=index
      if(ok)draft.prompt=$('prompt').value=''
      $('stop').hidden=!trial?.session
      show()
      await save()
      status(ok?'请到试运行窗口点击「启动两项计时」核对数字，再回来提出修改。':'源码和 ZIP 已保存，请检查试运行环境及 WebView2。')
    }catch(error){
      status((error.detail||error.message)+' 需求草稿仍在。')
    }finally{$('form').disabled=false}
  }
}
