import {create,templates} from './templates.js'
import {inspect} from './inspect.js'

const [,title,,name]=templates.find(([id])=>id==='tasks')
export function meter(plan,revision){
  if(plan?.ask)throw Error('需要你决定 · '+String(plan.ask).slice(0,200))
  if(plan?.kind!=='tasks'||typeof plan.format!=='string'||plan.format.length>60||
    plan.format.split('{count}').length!==2||/[\x00-\x1f]/.test(plan.format)||
    typeof plan.hideIdle!=='boolean'||Object.keys(plan).some(k=>!['kind','format','hideIdle'].includes(k)))
    throw Error('模型没有返回可用的计数方案。请明确显示方式，新增权限和其他功能需另行确认。')
  const files=create('tasks',name,title)
  const doc=JSON.parse(files['plugin.json'])
  doc.version='1.0.'+revision
  files['plugin.json']=JSON.stringify(doc,null,2)+'\n'
  // Treat all model text as a string literal, including $ and backticks.
  const render=n=>'button.textContent = '+JSON.stringify(plan.format)+".replace('{count}', String("+n+"))"+
    (plan.hideIdle?'\n    button.hidden = '+n+' === 0':'')
  files['main.js']=files['main.js'].replace("button.textContent = '进行中 0'",()=>render('0'))
    .replace("button.textContent = '进行中 ' + active.length",()=>render('active.length'))
  const {front,errors}=inspect(files)
  if(errors.length||front.permissions.join()!=='tasks.summary'||!front.views.includes('titlebar'))
    throw Error('模板检查失败，请核对工具包版本。')
  return files
}
