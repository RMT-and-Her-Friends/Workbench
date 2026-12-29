import test from 'node:test'
import assert from 'node:assert/strict'
import {reviewContext,planReview,automaticCaller} from '../packs/macro/assist-plan.js'
import {validateArgs} from '../packs/macro/fields.js'
import {stepHistory} from '../packs/macro/history.js'

const tool={plugin:'ext',server:'a',rawName:'wait',title:'等待',macro:{macro:true},definition:'trusted',
  parameters:{properties:{ms:{type:'integer',minimum:0},text:{type:'string'}},required:['ms']}}
const flow={...tool,rawName:'loop',flow:{branches:{body:'循环体'}}}
const disabled={...tool,rawName:'blocked',blocked:true}
const event={...tool,rawName:'source',macro:{trigger:{mode:'event'}}}
const tools=[tool,flow,disabled,event]
const node={id:'wait',kind:'tool',plugin:'ext',server:'a',rawName:'wait',args:{ms:2,text:'private'},breakpoint:true}
const macro=(id,steps)=>({id,name:id,kind:'macro',steps})
const call=macroId=>({kind:'call',id:'call',macroId,args:{}})
function review(item,selected=[],mode='edit',details=false,items=[item]){
  return reviewContext({item,items,selected:new Set(selected),mode,instruction:'要求',details,tools})
}
let serial=0
const plan=(r,result)=>planReview(r,{summary:'建议',...result},()=>String(++serial),
  n=>n.args?validateArgs(n,tool):'')
const draft={action:'ext/a/wait',args:{ms:4}}

test('draft defaults follow provided selectors and never erase explicit incompatible arguments',()=>{
  const conditional={...tool,macro:{macro:true,fieldWhen:{ms:{field:'mode',values:['wait']}}},
    parameters:{required:['mode'],properties:{
      mode:{type:'string',enum:['wait','skip'],default:'wait'},ms:{type:'integer',default:10}
    }}}
  const item=macro('m',[])
  const r=reviewContext({item,items:[item],mode:'draft',instruction:'生成',tools:[conditional]})
  const make=(...params)=>planReview(r,{steps:params.map(args=>({...draft,args}))},
    ()=>String(++serial),n=>validateArgs(n,conditional))
  assert.throws(()=>make({mode:'skip',ms:10}),/不使用/)
  const bound={mode:{$var:'动作'}}
  make({mode:'skip'},{mode:'wait'},{mode:'wait',ms:0},bound).apply(item)
  assert.deepEqual(item.steps.map(n=>n.args),[{mode:'skip'},{mode:'wait',ms:10},{mode:'wait',ms:0},bound])
})

test('assistant keeps server, action and literal escape sequences distinct in edits and drafts',()=>{
  const first={...tool,rawName:'worker/wait'}
  const second={...tool,server:'a/worker',definition:'other',title:'其他',
    parameters:{properties:{seconds:{type:'integer'}}}}
  const literal={...tool,rawName:'worker%2Fwait',definition:'literal'}
  const step={...node,rawName:first.rawName},item=macro('m',[step])
  const options={item,items:[item],selected:new Set([step]),instruction:'修改',tools:[first,second,literal]}
  const edit=reviewContext({...options,mode:'edit'})
  assert.deepEqual(edit.context.catalog.map(t=>t.title),[first.title])
  assert.deepEqual(Object.keys(edit.context.catalog[0].fields),['ms','text'])
  assert.throws(()=>plan(edit,{changes:[{index:1,args:{seconds:1}}]}))
  plan(edit,{changes:[{index:1,args:{ms:5}}]}).apply(item)
  assert.equal(step.args.ms,5)
  assert.throws(()=>reviewContext({...options,mode:'edit',tools:[second,literal]}),/未启用/)
  const r=reviewContext({...options,mode:'draft'})
  const actions=r.context.catalog.map(t=>t.action)
  assert.equal(new Set(actions).size,3)
  assert.throws(()=>plan(r,{steps:[{action:'ext/a/worker/wait',args:{ms:1}}]}))
  const steps=actions.map((action,i)=>({action,args:i===1?{seconds:2}:{ms:1}}))
  planReview(r,{steps},()=>String(++serial),()=>'').apply(item)
  assert.deepEqual(item.steps.slice(1).map(n=>[n.server,n.rawName,n.definition]),
    options.tools.map(t=>[t.server,t.rawName,t.definition]))
})

test('draft only uses currently contributed actions, local definitions and fresh ids',()=>{
  const item=macro('m',[node]),r=review(item,[],'draft')
  assert.deepEqual(r.context.catalog.map(s=>s.action),['ext/a/wait','ext/a/loop'])
  assert.doesNotMatch(JSON.stringify(r.context),/trusted|private|breakpoint/)
  const p=plan(r,{steps:[{action:'ext/a/loop',args:{ms:3},branches:{body:[draft]}},
    {action:'set',name:'结果',value:1},{action:'return',value:{$var:'宏.结果'}}]})
  assert.equal(item.steps.length,1)
  p.apply(item)
  const loop=item.steps[1],child=loop.branches.body[0]
  assert.equal(loop.kind,'flow')
  assert.equal(child.definition,'trusted')
  assert.notEqual(child.id,loop.id)
  assert.equal(item.steps[2].scope,'macro')
  assert.equal(p.rows.length,4)
})

test('unauthorized actions, links, non-finite values, hidden metadata and malformed branches fail closed',()=>{
  const r=review(macro('m',[]),[],'draft')
  for(const x of [{...draft,id:'old'},{...draft,definition:'fake'},{...draft,action:'ext/a/source'},
    {...draft,action:'ext/a/blocked'},{...draft,args:{ms:3,unknown:5}},{...draft,args:{ms:-1}},
    {...draft,args:{ms:Infinity}},{...draft,args:{ms:{$var:'x..y'}}},
    {action:'return',value:JSON.parse('{"__proto__":1}')},{action:'ext/a/loop',args:{ms:1},branches:{}},
    {action:'set',name:'x',value:1,scope:'shared'}]){
    assert.throws(()=>plan(r,{steps:[x]}))
  }
  assert.throws(()=>plan(r,{steps:Array(65).fill(draft)}))
  assert.throws(()=>plan(r,{steps:[draft],triggers:[]}))
})

test('nested selections expose only opted-in fields, patch atomically and undo/redo together',()=>{
  const first=structuredClone(node),second={kind:'return',value:'second',id:'r'}
  const item=macro('m',[{kind:'group',body:[first],id:'g'},second,{...node,id:'hidden',args:{text:'never'}}])
  const chosen=[first,second],r=review(item,chosen),h=stepHistory()
  assert.doesNotMatch(JSON.stringify(r.context),/private|second|never/)
  assert.equal(review(item,chosen,'edit',true).context.steps[0].args.text,'private')
  assert.doesNotMatch(JSON.stringify(review(item,chosen,'edit',true).context),/never/)
  h.watch(item)
  const one={index:1,args:{ms:20}}
  for(const invalid of [one,{index:2,args:{}},{index:3,value:0},{index:0,value:1},{index:2,value:0,disabled:false}]){
    assert.throws(()=>plan(r,{changes:[one,invalid]}))
    assert.equal(first.args.ms,2)
  }
  const p=plan(r,{changes:[one,{index:2,value:false}]})
  assert.equal(first.args.ms,2)
  p.apply(item)
  h.record(item)
  assert.deepEqual(first.args,{ms:20,text:'private'})
  assert.ok(first.breakpoint)
  assert.equal(second.value,false)
  h.move(item,'undo',[item])
  assert.equal(first.args.ms,2)
  assert.equal(second.value,'second')
  h.move(item,'redo',[item])
  assert.equal(second.value,false)
})

test('local variable and call analysis traverses groups without leaking values, and catches indirect automation',()=>{
  const item=macro('selected',[{kind:'variable',op:'set',scope:'macro',name:'数量',id:'s',value:'secret'},call('missing')])
  const b=macro('b',[{kind:'group',body:[call(item.id)]}]),a=macro('a',[call('b')])
  a.triggers=[{enabled:true,args:{text:'secret'}}]
  const items=[a,b,item]
  const analysis=review(item,[],'inspect',false,items)
  const {variables,calls,callers}=analysis.context.relations
  assert.equal(variables[0].path,'宏.数量')
  assert.equal(calls[0].target,null)
  assert.equal(callers[0].name,'b')
  assert.doesNotMatch(JSON.stringify(analysis.context),/secret/)
  assert.throws(()=>plan(analysis,{steps:[draft]}))
  assert.equal(automaticCaller(item,items),a)
  b.steps[0].disabled=true
  assert.equal(automaticCaller(item,items),undefined)
})
