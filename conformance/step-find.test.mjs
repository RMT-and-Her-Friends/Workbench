import test from 'node:test'
import assert from 'node:assert/strict'
import {stepIndex} from '../ui/macro/step-find.js'

const comment=(id,note)=>({kind:'comment',id,note})
const label=n=>n.title

test('search follows editor order and returns a step once, including disabled and folded branches',()=>{
  const steps=[{kind:'group',id:'group',title:'审核',collapsed:true,disabled:true,body:[
    {kind:'if',id:'if',left:'局部.状态',right:'审核',then:[
      {kind:'try',id:'try',body:[comment('body','审核')],catch:[comment('catch','审核')],finally:[comment('finally','审核')]}
    ],else:[{kind:'inline',id:'inline',title:'审核副本',body:[comment('inner','审核')]}]}
  ]},{kind:'flow',id:'flow',args:{},branches:{a:[comment('last','审核 审核')]}}]
  const search=stepIndex(steps,label)
  assert.deepEqual(search('审核'),['group','if','body','catch','finally','inline','inner','last'])
  assert.deepEqual(search('局部.状态'),['if'])
  assert.deepEqual(search('审核副本'),['inline'])
  assert.deepEqual(search('  '),[])
})

test('search finds full literal arguments, scoped variables, results, and displayed action names',()=>{
  const steps=[
    {kind:'call',id:'call',macroId:'internalID',args:{data:{list:[false,37,'a'.repeat(180)+'[v2].*']}}},
    {kind:'variable',id:'var',scope:'shared',name:'总额',op:'compareSet',value:42,expected:0},
    {kind:'tool',id:'tool',rawName:'copy_file',args:{path:{$var:'共享.总额'}},saveAs:'已复制',note:'复制到备份'},
    {kind:'task',id:'task',taskId:{$var:'当前任务'},timeoutMs:9500}
  ]
  const search=stepIndex(steps,n=>({call:'提交订单',var:'共享.总额',tool:'复制文件',task:'等待任务'})[n.id])
  for(const text of ['提交订单','false','37','  [V2].*  '])assert.deepEqual(search(text),['call'])
  for(const text of ['已复制','COPY_FILE','备份','复制文件'])assert.deepEqual(search(text),['tool'])
  assert.deepEqual(search('共享.总额'),['var','tool'])
  assert.deepEqual(search('0'),['var','task'])
  assert.deepEqual(search('当前任务'),['task'])
  assert.deepEqual(search('internalID'),[])
})

test('probe and fallback locator matches resolve to the owning step without indexing private metadata',()=>{
  const search=stepIndex([
    {kind:'flow',id:'timer',itemAs:'匹配项',feedback:{body:'检测状态'},args:{},branches:{body:[]},
      probe:{kind:'tool',id:'probe',title:'查找图片',args:{template_path:'C:\\icon.png'},definition:'opaqueHash'}},
    {kind:'target',id:'button',windowTitle:'记事本',locators:[
      {type:'text',args:{text:'保存'}},{type:'control',args:{automation_id:'SaveAs'},definition:'opaqueHash'}]}
  ],label)
  for(const text of ['查找图片','匹配项','检测状态','icon.png'])assert.deepEqual(search(text),['timer'])
  for(const text of ['记事本','保存','saveas'])assert.deepEqual(search(text),['button'])
  for(const text of ['opaqueHash','probe','timer'])assert.deepEqual(search(text),[])
})
