import {inspect} from './inspect.js'
import {create} from './templates.js'
import {meter} from './meter.js'

const $=id=>document.getElementById(id)
const sources=['plugin.json','main.js']
const parseable=files=>({...files,'plugin.json':files['plugin.json'].replace(/^\uFEFF/,'')})
function difference(before,after){
  const rows=[]
  for(const name of sources){
    const a=before[name].split('\n'),b=after[name].split('\n')
    let start=0
    while(start<a.length&&a[start]===b[start])start++
    while(a.length>start&&b.length>start&&a.at(-1)===b.at(-1)){a.pop();b.pop()}
    if(a.length===start&&b.length===start)continue
    rows.push(name+' · 第 '+(start+1)+' 行',...a.slice(start).map(x=>'− '+x),...b.slice(start).map(x=>'+ '+x))
  }
  return rows.join('\n')||'源码相同'
}

// Recover display settings only from the known template. Never evaluate a
// hand-written module or replace custom logic with a generated default.
function display(files){
  const text=files['main.js'].replaceAll('\r\n','\n')
  const plan={kind:'tasks',format:'进行中 {count}',hideIdle:false}
  if(text===create('tasks','task-meter','任务计数')['main.js'])return plan
  const match=text.match(/button\.textContent = ("(?:[^"\\]|\\.)*")\.replace\('\{count\}', String\(0\)\)/)
  if(!match)return
  try{
    plan.format=JSON.parse(match[1])
    plan.hideIdle=text.includes('button.hidden = active.length === 0')
    if(text===meter(plan,0)['main.js'])return plan
  }catch{}
}

export function projects(service,status,show){
  let current,selected
  const plan=()=>current&&display(current.files)
  function reset(){
    current=selected=null
    $('history').hidden=true
    $('diff').textContent=''
    $('result').textContent=''
    $('restore').disabled=true
    show()
  }
  function update(data){
    reset()
    current=data
    $('folder').value=data.folder
    $('history').hidden=false
    $('points').replaceChildren(...data.history.map(point=>{
      const option=document.createElement('option')
      option.value=point.id
      option.textContent=point.id.slice(0,15)+' · '+(point.commit?'Git '+point.commit.slice(0,9):point.revision.slice(0,9))
      return option
    }))
    $('compare').disabled=!data.history.length
    $('changes').textContent=(data.conflict?'目录已变化，操作已中止。':'')+
      (data.dirty?'当前源码尚未保留。先比较差异，再保留当前改动并试用。':'当前源码已有检查点。')+
      (!plan()?' 自定义代码可保留和试用，请用编辑器继续修改。':'')
    $('result').textContent='当前目录 · '+data.folder
    show()
  }
  async function request(action,extra={}){
    const folder=action==='open'?$('folder').value.trim():current.folder
    const result=await (await service()).call('project',{action,folder,revision:current?.revision,...extra})
    if(result.error)throw Error(result.error)
    if(result.conflict){
      update(result)
      throw Error('发现并发修改。已保留原件，请重新比较。')
    }
    return result
  }
  function button(id,fn){
    $(id).onclick=async()=>{
      $('form').disabled=true
      status('请核对本次目录和操作…')
      try{await fn()}
      catch(e){status(e.detail||e.message)}
      finally{$('form').disabled=false}
    }
  }
  const finish=result=>{
    update(result)
    const {trial,folder,zip,files}=result
    const ok=trial?.stage==='已激活'&&trial.plugins?.[0]?.subscriptions>0&&trial.mounts===1
    $('result').textContent='task-meter '+JSON.parse(parseable(files)['plugin.json']).version+' · '+(ok?'已激活并订阅任务':'试运行未通过')+
      '\n源码目录 · '+folder+'\n安装包 · '+zip+(trial?.session?'\n试运行 · '+trial.session:'')
    $('stop').hidden=!trial?.session
    status(ok?'请到试运行窗口点击「启动两项计时」核对数字，再回来提出修改。':'源码和 ZIP 已保存，请检查试运行环境及 WebView2。')
    return ok
  }
  $('folder').oninput=reset
  $('points').onchange=()=>{selected=null;$('diff').textContent='';$('restore').disabled=true}
  button('open',async()=>{
    reset()
    update(await request('open'))
    status('已读取源码，未发送给模型。')
  })
  button('keep',async()=>{
    if(inspect(parseable(current.files)).errors.length)throw Error('请先修复项目清单。')
    finish(await request('keep'))
  })
  button('compare',async()=>{
    const id=$('points').value
    const {target}=await request('compare',{id})
    $('diff').textContent=difference(current.files,target)
    selected={id,target:current.history.find(p=>p.id===id).revision}
    $('restore').disabled=current.dirty||selected.target===current.revision
    status(current.dirty?'请先保留当前源码，再比较并恢复。':'− 当前源码，+ 目标检查点。恢复后会重新试运行。')
  })
  button('restore',async()=>{
    if(!selected||current.dirty)throw Error('请先保留并比较。')
    finish(await request('restore',selected))
  })
  return {
    plan,finish,
    active:()=>!!current,
    ready(){
      if(!current&&$('folder').value.trim())throw Error('请先打开目录，或清空目录以新建项目。')
      if(current?.dirty)throw Error('请先保留当前修改。')
      if(current&&!plan())throw Error('检测到自定义源码，请在编辑器中修改。')
    },
    async generate(api,proposal){
      if(!current)return api.call('build',{files:meter(proposal,0)})
      const bom=current.files['plugin.json'].startsWith('\uFEFF')?'\uFEFF':''
      const doc=JSON.parse(parseable(current.files)['plugin.json'])
      const parts=doc.version.split('.')
      parts[2]=String(Number(parts[2])+1)
      doc.version=parts.join('.')
      const files={'plugin.json':bom+JSON.stringify(doc,null,2)+'\n','main.js':meter(proposal,0)['main.js']}
      return request('save',{files})
    }
  }
}
