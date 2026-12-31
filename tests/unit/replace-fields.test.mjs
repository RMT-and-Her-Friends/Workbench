import test from 'node:test'
import assert from 'node:assert/strict'
import {replacementRows,replacedText} from '../../packs/macro/replace-fields.js'

const macro=(...steps)=>({kind:'macro',steps})
const comment=note=>({kind:'comment',note})
const tool=args=>({kind:'tool',args})

test('while replacement visits comparison literals and its body without changing references',()=>{
  const loop={kind:'while',left:'宏.旧',op:'eq',right:{$var:'共享.旧'},
    extra:[{left:'宏.旧',op:'contains',right:'旧'}],body:[comment('旧')]}
  assert.deepEqual(replacementRows([macro(loop)],'旧').map(row=>row.path),[
    ['steps',0,'extra',0,'right'],['steps',0,'body',0,'note']
  ])
})

test('literal matches preserve whitespace and UTF-16 offsets and replace only chosen occurrences',()=>{
  const item=macro(comment('İ🐇  [A].*[a].* [A].*   aAaAa'))
  const [row]=replacementRows([item],'[a].*')
  assert.deepEqual(row.matches,[{start:5,end:10},{start:10,end:15},{start:16,end:21}])
  assert.equal(replacedText(row,'$&$1',[row.matches[0],row.matches[2]]),'İ🐇  $&$1[a].* $&$1   aAaAa')
  assert.equal(replacedText(row,'',[]),row.before)
  assert.equal(replacementRows([item],'  ')[0].matches.length,2)
  assert.equal(replacementRows([item],' [a].* ')[0].matches.length,1)
  assert.equal(replacementRows([item],'aa')[0].matches.length,2)
  assert.deepEqual(replacementRows([item],''),[])
})

test('selected subtrees follow saved branch order, including disabled ancestors and folded groups',()=>{
  const group={kind:'group',title:'旧',disabled:true,collapsed:true,body:[
    {kind:'if',left:'旧',right:'旧',then:[
      {kind:'try',body:[comment('旧')],catch:[comment('旧')],finally:[comment('旧')]}
    ],else:[{kind:'inline',title:'旧',args:{msg:'旧'},body:[comment('旧')]}]}
  ]}
  const items=[macro(comment('旧'),group),macro(comment('旧'))]
  const child=group.body[0].then[0].finally[0]
  const rows=replacementRows(items,'旧',{selected:new Set([group,child])})
  assert.deepEqual(rows.map(r=>r.order),['2','2.A1','2.A1.A1.A1','2.A1.A1.B1','2.A1.A1.C1','2.A1.B1','2.A1.B1.A1'])
  assert.ok(rows.every(r=>r.disabled&&r.item===items[0]))
  const only=replacementRows(items,'旧',{selected:new Set([child])})
  assert.equal(only.length,1)
  assert.equal(only[0].node,child)
  assert.ok(only[0].disabled)
  assert.deepEqual(replacementRows(items,'旧',{selected:new Set()}),[])
})

test('paths update a copy without touching bindings, metadata, object keys, defaults or unrelated types',()=>{
  const flow={kind:'flow',id:'旧',plugin:'旧',rawName:'旧',server:'旧',title:'旧',definition:'旧',
    args:{window_id:{$window:'旧窗口'},data:[{$var:'旧'},{$var:'旧',other:1},true,null,42]},
    probe:tool({template_path:'C:\\旧.png'}),itemAs:'旧',feedback:{旧:'旧'},branches:{旧:[
      {kind:'variable',scope:'shared',name:'旧',op:'compareSet',value:{旧:'旧'},expected:['旧'],saveAs:'旧'},
      {kind:'variable',name:'旧',op:'read',value:'旧'},
      {kind:'call',macroId:'旧',args:{旧:'旧',ref:{$var:'旧'}}},
      {kind:'return',value:{nested:['旧',{$var:'旧'}]}},
      {kind:'task',taskId:'旧'},
      {kind:'task',taskId:{$var:'旧'}},
    ]}}
  const item={...macro(flow),id:'旧',name:'旧',action:{inputs:[{name:'旧',default:'旧'}]}}
  const before=structuredClone(item),copy=structuredClone(item)
  const rows=replacementRows([item],'旧')
  assert.equal(rows.length,8)
  assert.equal(rows[2].node,flow)
  assert.equal(rows[2].order,'1')
  for(const row of rows){
    const parent=row.path.slice(0,-1).reduce((value,key)=>value[key],copy)
    assert.equal(parent[row.path.at(-1)],row.before)
    parent[row.path.at(-1)]=replacedText(row,'新')
  }
  const next=copy.steps[0],steps=next.branches.旧
  assert.deepEqual(next.args,{window_id:{$window:'新窗口'},data:[{$var:'旧'},{$var:'新',other:1},true,null,42]})
  assert.equal(next.probe.args.template_path,'C:\\新.png')
  assert.deepEqual(steps[0].value,{旧:'新'})
  assert.deepEqual(steps[0].expected,['新'])
  assert.deepEqual(steps[2].args,{旧:'新',ref:{$var:'旧'}})
  assert.deepEqual(steps[3].value,{nested:['新',{$var:'旧'}]})
  assert.equal(steps[4].taskId,'新')
  assert.deepEqual(item,before)
})

test('drafts mask only their stale backing fields, including whole JSON and in-progress call rows',()=>{
  const item=macro(
    {...tool({name:'旧',data:['旧']}),drafts:{data:'旧'}},
    {...tool({name:'旧'}),drafts:{'':'旧'},note:'旧'},
    {kind:'call',args:{x:'旧'},drafts:{call:[{name:'旧',value:'旧'}]}},
    {kind:'inline',args:{a:'旧',b:'旧'},body:[],drafts:{action:{a:'旧'}}},
    {kind:'if',right:'旧',drafts:{right:'旧'},then:[],else:[]},
    {kind:'variable',op:'compareSet',value:'旧',expected:'旧',drafts:{expected:'旧'}},
    {kind:'return',value:'旧',drafts:{value:'旧'}},
    {kind:'flow',args:{},branches:{},probe:{...tool({x:'旧'}),drafts:{x:'旧'}}},
    {kind:'target',locators:[{type:'plugin',args:{x:'旧'},drafts:{x:'旧'}}]})
  assert.deepEqual(replacementRows([item],'旧').map(r=>r.path),[
    ['steps',0,'args','name'],['steps',1,'note'],['steps',3,'args','b'],['steps',5,'value']])
})

test('window and locator fields belong to the target, including literal-only plugin data',()=>{
  const target={kind:'target',scope:'window',windowTitle:'旧',locators:[
    {type:'text',args:{text:'旧'}},{type:'image',args:{template_path:'C:\\旧.png'}},
    {type:'control',args:{automation_id:'旧',parent_name:'旧'}},
    {type:'plugin',rawName:'旧',args:{payload:{$var:'旧'}}}]}
  const rows=replacementRows([macro(target)],'旧')
  assert.deepEqual(rows.map(r=>r.path.at(-1)),['windowTitle','text','template_path','automation_id','parent_name','$var'])
  assert.ok(rows.every(r=>r.node===target))
  for(const i of [0,1,3])assert.throws(()=>replacedText(rows[i],' '),/不能为空/)
  const [image]=replacementRows([macro(target)],'C:\\')
  assert.throws(()=>replacedText(image,''),/绝对路径/)
})

test('batch image paths and plugin locator choices are checked against their own rules',()=>{
  const images={...tool({template_paths:['C:\\图.png','D:\\图.png']}),plugin:'rmt-vision'}
  const target={kind:'target',locators:[{type:'plugin',plugin:'finder',args:{mode:'图'}}]}
  const schema=n=>n.kind==='tool'&&n.plugin==='finder'?{properties:{mode:{enum:['图','文']}}}:undefined
  const item=macro(images,target)
  const rows=replacementRows([item],'图',{schema})
  assert.equal(rows.length,3)
  assert.equal(replacedText(rows[1],'新图'),'D:\\新图.png')
  assert.equal(replacedText(rows[2],'文'),'文')
  assert.throws(()=>replacedText(rows[2],'字'),/有效选项/)
  const [drive]=replacementRows([item],'C:\\')
  assert.throws(()=>replacedText(drive,''),/绝对路径/)
})

test('reject invalid edits, leave optional notes removable, and validate only selected occurrences',()=>{
  const probe=tool({items:[{mode:'AA',limit:'A',fixed:'A'}]})
  const schema=node=>node===probe?{properties:{items:{items:{properties:{
    mode:{enum:['AA','BA']},limit:{minLength:1,maxLength:2},fixed:{const:'A'}
  }}}}}:undefined
  const item=macro({kind:'group',title:'A',body:[]},comment('A'),{kind:'break',note:'A'},
    {kind:'flow',args:{window_id:{$window:'A'}},probe,branches:{}},
    {kind:'call',macroId:'remote',args:{x:'A'}})
  const action=id=>id==='remote'?{inputs:[{name:'x',type:'choice',options:['A','B']}]}:undefined
  const rows=replacementRows([item],'A',{schema,action})
  assert.equal(rows.length,7)
  for(const i of [0,1,3])assert.throws(()=>replacedText(rows[i],' '),/不能为空/)
  assert.equal(replacedText(rows[2],''),'')
  assert.throws(()=>replacedText(rows[4],'B'),/有效选项/)
  assert.equal(replacedText(rows[4],'B',[rows[4].matches[0]]),'BA')
  assert.throws(()=>replacedText(rows[5],''),/至少/)
  assert.throws(()=>replacedText(rows[5],'123'),/最多/)
  assert.equal(replacedText(rows[5],'🐇🐇'),'🐇🐇')
  assert.throws(()=>replacedText(rows[6],'C'),/有效选项/)
})
