import assert from 'node:assert/strict'
import test from 'node:test'
import {archivePlan,archiveBinding,archiveMacro} from '../../packs/macro/agent-archive.js'

const tool={group:'files',plugin:'rmt-files',server:'files',rawName:'archive_files',
  definition:'install-tool',macroDefinition:'archive-v1',macro:true,localOnly:true,readOnly:false}
const snapshot=(props={},stamp='install')=>({tools:[{...tool,...props}],
  inventory:{plugins:[{name:'rmt-files',stamp,version:'0.3.0'}]}})
const plan={name:'下载文件归档',time:'20:00'}

test('Agent 只能建议宏名与每日时刻，不能带入步骤、目标、授权或执行指令',()=>{
  assert.deepEqual(archivePlan(plan),plan)
  assert.equal(archivePlan({...plan,time:''}).time,'')
  for(const extra of [{steps:[]},{destination:'D:\\私有'},{enabled:true},{run:true},
    {time:'24:00'},{time:null},{name:'\u202e反向'},{name:'  '}])
    assert.throws(()=>archivePlan({...plan,...extra}),/归档建议/)
})

test('另存前复核本机归档工具、禁用状态、安装指纹和动作定义',()=>{
  const first=archiveBinding(snapshot())
  assert.equal(archiveBinding(snapshot(),first).stamp,'install')
  for(const changed of [{blocked:true},{localOnly:false},{readOnly:true},{server:'other'},
    {macroDefinition:'new'},{definition:'new'}])assert.throws(()=>archiveBinding(snapshot(changed),first))
  assert.throws(()=>archiveBinding(snapshot({},'reinstalled'),first),/变化/)
})

test('草稿以手填目录和新编号另存，定时保持关闭，清空时刻改为手动',()=>{
  const draft={...plan,from:'D:/下载',to:'D:\\归档'}
  let id=0
  const make=(fields={},calendar=true)=>archiveMacro({...draft,...fields},tool,{uuid:()=>String(++id),
    calendar,toolNode:(spec,id)=>({id,kind:'tool',definition:spec.macroDefinition})})
  const first=make(),second=make({time:''},false)
  assert.notEqual(first.id,second.id)
  assert.notEqual(first.steps[0].id,second.steps[0].id)
  assert.deepEqual(first.steps[0].args,{path:'D:\\下载',destination:'D:\\归档'})
  assert.deepEqual(first.triggers,[{id:first.triggers[0].id,kind:'daily',time:plan.time,enabled:false}])
  assert.deepEqual(second.triggers,[])
  for(const to of ['','D:\\下载\\','d:\\下载','E:\\归档','D:\\..\\归档','\\\\server\\share','D:\\目标\n'])
    assert.throws(()=>make({to}))
  assert.throws(()=>make({},false),/不支持定时/)
})
