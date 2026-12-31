import test from 'node:test'
import assert from 'node:assert/strict'
import {stepIndex,libraryIndex} from '../../packs/macro/step-find.js'
import {replacementRows} from '../../packs/macro/replace-fields.js'
import {replacementChange,prepareReplacement} from '../../packs/macro/replace-change.js'

const comment=(id,note)=>({kind:'comment',id,note})
const label=n=>n.title

test('library names locate empty and nested items by ID without matching every descendant',()=>{
  const items=[
    {kind:'macro',id:'empty',name:'Export',parent:'sub',steps:[]},
    {kind:'macro',id:'filled',name:'EXPORT',parent:'root',steps:[comment('note','Export twice')]},
    {kind:'folder',id:'sub',parent:'root',name:'归档'},
    {kind:'folder',id:'root',name:'项目'},
    {kind:'folder',id:'emptyFolder',name:'归档'}
  ]
  const search=libraryIndex(items,label)
  const folders=search('归档')
  assert.deepEqual(folders.map(g=>[g.path,g.folders.map(f=>f.id),g.macros.length]),
    [[['项目'],['sub'],0],[[],['emptyFolder'],0]])
  assert.deepEqual(search(' export ').map(g=>[g.path,g.macros.map(m=>[m.id,m.nameMatch,m.hits.length])]),
    [[['项目','归档'],[['empty',true,0]]],[['项目'],[['filled',true,1]]]])
  assert.equal(search('twice')[0].macros[0].nameMatch,false)
  assert.deepEqual(search('emptyFolder'),[])
})

test('variable paths, action outputs and names are locatable but only step literals are rewritten',()=>{
  const items=[
    {kind:'folder',id:'folder',name:'归档'},
    {kind:'macro',id:'macro',parent:'folder',name:'归档',action:{output:'共享.归档'},steps:[
      {kind:'variable',id:'set',scope:'shared',name:'归档',op:'set',value:1,note:'归档'},
      {kind:'inline',id:'inline',action:{output:'共享.归档'},args:{},body:[]},
      {kind:'return',id:'return',value:{$var:'共享.归档'}}
    ]}
  ]
  const search=libraryIndex(items,label)
  const hits=search('共享.归档')[0].macros[0].hits
  assert.deepEqual(hits.map(h=>h.id),['set','inline','return','$output'])
  assert.deepEqual(replacementRows(items,'共享.归档'),[])
  const rows=replacementRows(items,'归档')
  assert.deepEqual(rows.map(r=>r.path),[['steps',0,'note']])
  const expected=structuredClone(items)
  expected[1].steps[0].note='存放'
  const change=replacementChange(rows.map(row=>({row,matches:row.matches})),'存放')
  prepareReplacement({items},change).apply()
  assert.deepEqual(items,expected)
})

test('library search keeps owner IDs, folder paths, step numbers and inherited disabled state',()=>{
  const items=[
    {id:'a',kind:'macro',parent:'sub',name:'归档',steps:[
      {id:'g',kind:'group',title:'准备',disabled:true,body:[
        {id:'if',kind:'if',then:[],else:[comment('same','交接记录')]}]}]},
    {id:'b',kind:'macro',parent:'sub',name:'导出',steps:[comment('same','交接记录')]},
    {id:'c',kind:'macro',parent:'other',name:'归档',steps:[comment('same','交接记录')]},
    {id:'d',kind:'macro',parent:null,name:'空',steps:[]},
    {id:'sub',kind:'folder',parent:'root',name:'项目'},
    {id:'root',kind:'folder',parent:null,name:'工作'},
    {id:'other',kind:'folder',parent:null,name:'项目'}
  ]
  const original=structuredClone(items)
  const search=libraryIndex(items,n=>n.title||n.note)
  const found=search('交接')
  assert.deepEqual(found.map(g=>g.path),[['工作','项目'],['项目']])
  assert.deepEqual(found.map(g=>g.macros.map(m=>m.id)),[['a','b'],['c']])
  assert.deepEqual(found.flatMap(g=>g.macros.flatMap(m=>m.hits.map(h=>[h.id,h.order,h.disabled]))),
    [['same','1.A1.B1',true],['same','1',false],['same','1',false]])
  assert.deepEqual(search('  '),[])
  assert.deepEqual(search('不存在'),[])
  assert.deepEqual(items,original)
})

test('library and local search agree for shared variables, tools and called macros',()=>{
  const steps=[
    {id:'get',kind:'tool',rawName:'lookup',args:{key:{$var:'共享.订单号'}}},
    {id:'call',kind:'call',args:{},macroId:'target'},
    {id:'note',kind:'comment',note:'查验共享.订单号'}
  ]
  const label=(n,targets)=>n.kind==='call'?['调用宏',targets.get(n.macroId)]:n.rawName||n.note
  const local=stepIndex(steps,n=>label(n,new Map([['target','打印标签']])))
  const search=libraryIndex([{kind:'macro',id:'root',name:'查询',steps},
    {kind:'macro',id:'target',name:'打印标签',steps:[]}],label)
  for(const term of ['共享.订单号','  LOOKup ','打印标签']){
    const [{path,macros}]=search(term)
    assert.deepEqual(path,[])
    assert.deepEqual(macros[0].hits.map(h=>h.id),local(term))
  }
})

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
