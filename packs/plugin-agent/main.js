import {projects} from './projects.js'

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
  const {endpoint,model,prompt}=await ctx.storage.get('project')??{}
  const draft={endpoint,model,prompt}
  const status=text=>{$('status').textContent=text}
  const show=()=>{
    $('scope').textContent='接收方 · '+(recipient()||'请填写无凭据和查询参数的 HTTPS 或本机 HTTP 地址')+'   模型 · '+$('model').value+
      (project.plan()?'\n上版 · '+JSON.stringify(project.plan()):'')
    $('consent').checked=false
    $('caption').textContent=project.active()?'要求修改':'描述需求'
    $('generate').textContent=project.active()?'修改并重载':'创建并试运行'
  }
  const project=projects(service,status,show)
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
      project.ready()
      const key=$('key').value
      await save()
      const api=await service()
      status('正在请求显示方案…')
      const reply=await api.call('plan',{endpoint,model,prompt,key,previous:project.plan()??null})
      if(reply.error)throw Error(reply.error)
      status('正在保存源码和 ZIP，加载独立工作台…')
      const result=await project.generate(api,reply.plan)
      if(result.error)throw Error(result.error)
      if(project.finish(result))draft.prompt=$('prompt').value=''
      await save()
    }catch(error){
      status((error.detail||error.message)+' 需求草稿仍在。')
    }finally{$('form').disabled=false}
  }
}
