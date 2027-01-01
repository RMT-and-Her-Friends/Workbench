import test from 'node:test'
import assert from 'node:assert/strict'
import {macroExecutor,showOperationEvidence} from '../../packs/macro/task-provider.js'

const task={id:'host-id',traceId:'shared-trace',runId:'child-run',name:'父任务',state:'error',native:true}
const row={ownerId:'child',nodeId:'write',operationId:'original',attempt:1,
  plugin:'writer',server:'writer/local',rawName:'append',sourceStamp:'install',definition:'definition',
  argumentsDigest:'digest',parameters:'text（已隐藏）',target:'原文件',effect:'unknown',
  evidence:'提供方未返回回执',current:'当前目标已更改'}

test('任务中心只为可核对的历史运行提供入口，保留独立的日志与权限操作',()=>{
  function actions(operation){
    let adapter
    macroExecutor({present(source,view){adapter=view}},{operation})
    return (record,finished=true)=>adapter.actions(record,{finished,pinned:true})
  }
  const seen=[],view=actions(record=>seen.push(record.runId))
  const action=list=>list.find(a=>a.role==='task-operation')
  const record={...task,result:'权限已撤销'}
  const choices=view(record)
  assert.deepEqual(choices.map(a=>a.role),['task-operation','task-journal','task-security'])
  assert.equal(action(choices).reveal,true)
  action(choices).run()
  action(view({...task,runId:'stopped-run',state:'stopped'})).run()
  assert.deepEqual(seen,['child-run','stopped-run'])
  assert.equal(action(actions()(task)),undefined)
  assert.equal(action(view(task,false)),undefined)
  for(const patch of [{id:undefined},{runId:undefined},{state:'skipped'},{native:false}])
    assert.equal(action(view({...task,...patch})),undefined)
})

// Exercise the real dialog callbacks without a WebView.
class Element extends EventTarget {
  dataset={}
  children=[]
  append(...children){this.children.push(...children)}
  replaceChildren(...children){this.children=children}
  get textContent(){return this.children.map(c=>c.textContent??c).join('')}
  set textContent(text){this.replaceChildren(text)}
  find(role){
    if(this.dataset.role===role)return this
    for(const child of this.children){
      const found=child.find?.(role)
      if(found)return found
    }
  }
  contains(child){return this.children.includes(child)}
  remove(){this.replaceChildren()}
  close(){this.open=false;this.dispatchEvent(new Event('close'))}
}
function panel(t,request,record=task){
  const old=globalThis.document
  t.after(()=>{if(old)globalThis.document=old;else delete globalThis.document})
  globalThis.document={createElement:()=>new Element()}
  const d=new Element(),locations=[]
  const loaded=showOperationEvidence(record,{
    request,dialog(title,content){d.open=true;d.append(content);return d},
    button(role,label,onclick){return Object.assign(new Element(),{dataset:{role},onclick})},
    owner:id=>id==='child'?{kind:'macro',name:'子宏',steps:[{kind:'group',body:[{id:'write'}]}]}:null,
    reveal:(...args)=>locations.push(args)
  })
  return {loaded,d,locations,find:key=>d.find('operation-'+key)}
}

test('中断后仅按原运行号核对，分列当次参数、当前配置和证据，返回对应子宏步骤',async t=>{
  const calls=[]
  const {loaded,find,d,locations}=panel(t,async(...args)=>{
    calls.push(args)
    return {rows:[{...row,effect:calls.length===1?'unknown':'applied'}]}
  })
  await loaded
  assert.match(d.textContent,/任务失败/)
  assert.equal(find('effect').textContent,'结果未知')
  assert.match(find('action').textContent,/勿重复执行/)
  assert.match(find('parameters').textContent,/text（已隐藏）/)
  assert.match(find('current').textContent,/目标已更改/)
  assert.match(find('source').textContent,/未返回回执/)
  assert.match(find('location').textContent,/子宏 · 第 1\.A1 步/)
  await find('refresh').onclick()
  assert.equal(find('effect').textContent,'已生效')
  assert.match(d.textContent,/任务失败/)
  assert.deepEqual(calls,Array(2).fill(['macro.operationEvidence',{runId:'child-run',taskId:'host-id'}]))
  find('locate').onclick()
  assert.deepEqual(locations,[['child','write']])
  assert.equal(d.open,false)
})

test('原步骤已删除、证据过期或失去查看权限时不借用其他步骤和上次查询结果',async t=>{
  const responses=['notSent','partial','unexpected'].map(effect=>[{...row,effect,ownerId:'removed'}])
  responses.push([])
  const {loaded,d,find}=panel(t,async()=>{
    if(!responses.length)throw Error('private content')
    return {rows:responses.shift()}
  })
  await loaded
  assert.equal(find('effect').textContent,'未发出')
  assert.equal(find('locate'),undefined)
  for(const expected of ['部分生效','结果未知']){
    await find('refresh').onclick()
    assert.equal(find('effect').textContent,expected)
  }
  await find('refresh').onclick()
  assert.match(d.textContent,/没有可核对的记录/)
  assert.equal(find('item'),undefined)
  await find('refresh').onclick()
  assert.match(d.textContent,/暂时无法核对/)
  assert.doesNotMatch(d.textContent,/private content/)
})

test('重开宏编辑器由服务提供最近运行，切换后只核对选中的运行号',async t=>{
  const calls=[]
  const {loaded,find,d}=panel(t,async(method,input)=>{
    calls.push([method,input])
    if(method==='macro.recentOperations')return {runIds:['new','old']}
    return {rows:[{...row,operationId:input.runId+'-operation'}]}
  },null)
  await loaded
  assert.doesNotMatch(d.textContent,/任务失败/)
  assert.equal(find('item').dataset.operationId,'new-operation')
  const choice=find('run-id')
  choice.value='old'
  await choice.onchange()
  await find('refresh').onclick()
  assert.equal(find('item').dataset.operationId,'old-operation')
  assert.deepEqual(calls,[['macro.recentOperations',{}],
    ...['new','old','old'].map(runId=>['macro.operationEvidence',{runId}])])
})

test('关闭核对窗口后到达的历史列表不会触发查询',async t=>{
  const pending=Promise.withResolvers(),calls=[]
  const {loaded,d}=panel(t,method=>{calls.push(method);return pending.promise},null)
  d.close()
  pending.resolve({runIds:['late']})
  await loaded
  assert.deepEqual(calls,['macro.recentOperations'])
})
