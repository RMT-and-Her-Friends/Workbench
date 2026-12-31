import assert from 'node:assert/strict'
import test from 'node:test'
import {findCalls,planEdit} from '../../packs/macro/action-links.js'
import {definitionIssue} from '../../packs/macro/action.js'
import {snapshotClipboard,resolveClipboard} from '../../packs/macro/clipboard-links.js'
import {copySteps} from '../../packs/macro/expand.js'
import {stepHistory} from '../../packs/macro/history.js'

const ref=$var=>({$var})
const input=(id,name,type='text')=>({id,name,type})
const action=(...inputs)=>({enabled:true,inputs})
const macro=(id,steps=[])=>({kind:'macro',id,name:id,steps})
const call=args=>({kind:'call',id:'call',macroId:'target',args})
const ret=value=>({kind:'return',id:'return',value})

function fixture(steps){
  const item=macro('caller',steps),dest=macro('dest')
  const target=macro('target',[ret(ref('参数.源'))])
  target.action=action(input('a','源'),input('b','目标'))
  const bindings={shared:{总额:'S'},revision:1}
  const items=[item,dest,target]
  const links={lookupMacro:id=>items.find(m=>m.id===id),getBindings:()=>bindings,
    targets:()=>items.filter(m=>m!==dest).map(m=>[m.id,m.name])}
  const edit=next=>planEdit({item:target,action:next,names:new Map(),calls:findCalls(items,target),
    path:m=>m.name,triggerName:t=>t.id})
  const copy=(nodes=item.steps)=>snapshotClipboard(nodes,item,links)
  const paste=(clip,choices,owner=dest,list=owner.steps)=>
    resolveClipboard(clip,{...links,item:owner,list,index:list.length},choices)
  return {item,dest,target,items,bindings,edit,copy,paste}
}

test('calls and clipboard follow IDs across reorder, two renames, a swap and unrelated revisions',()=>{
  const {item,target,bindings,edit,copy,paste}=fixture([call({源:'甲',目标:'乙',extra:false})])
  target.triggers=[{id:'timer',args:{源:0,目标:false}}]
  const clip=copy()
  edit(action(input('b','暂存'),input('a','目标'))).apply()
  edit(action(input('a','目标'),input('b','源'))).apply()
  bindings.revision=100
  assert.deepEqual([clip.source,clip.revision],['caller',1])
  const {nodes,questions}=paste(clip)
  assert.deepEqual(questions,[])
  assert.deepEqual(item.steps[0].args,{目标:'甲',源:'乙',extra:false})
  assert.deepEqual(target.triggers[0].args,{目标:0,源:false})
  assert.deepEqual(nodes,item.steps)
  assert.equal(nodes[0].args[target.steps[0].value.$var.split('.')[1]],'甲')
  assert.deepEqual(clip.nodes[0].args,{源:'甲',目标:'乙',extra:false})
})

test('delete and recreate needs explicit binding, even when all names and types match',()=>{
  const {target,item,edit,copy,paste}=fixture([call({源:'甲'})])
  const clip=copy()
  target.triggers=[{id:'timer',args:{源:'甲'}}]
  const next=action(input('new','源'),input('b','目标'))
  next.presets=[{name:'原预设',args:{源:'甲'}}]
  const original=target.action
  assert.throws(()=>edit(next),/当前宏 · 步骤 1.*源.*新参数/)
  assert.equal(target.action,original)
  target.action=next
  const blocked=paste(clip)
  assert.equal(blocked.nodes,null)
  assert.match(blocked.questions[0].text,/步骤 1.*源.*甲/)
  const choices=new Map([[blocked.questions[0].key,'目标']])
  assert.deepEqual(paste(clip,choices).nodes[0].args,{目标:'甲'})
  next.inputs[0].id='newer'
  assert.notEqual(paste(clip).stamp,blocked.stamp)
  target.action=original
  assert.deepEqual(paste(clip).nodes,item.steps)
  const remove=edit(action(input('b','目标')))
  remove.apply()
  assert.throws(()=>edit(next),/caller · 步骤 1.*源.*新参数/)
  item.steps=[]
  assert.throws(()=>edit(next),/触发器 · timer.*源.*新参数/)
  target.triggers=[]
  target.action.presets=structuredClone(next.presets)
  assert.throws(()=>edit(next),/预设 · 原预设.*新参数/)
})

test('cut keeps dormant calls and drafts through rollback, identity recovery and a single undo/redo',()=>{
  const invoke={...call({源:'甲'}),drafts:{action:{源:'未完成'},call:[{name:'源',value:'甲'}]}}
  const {item,dest,target,copy,paste,items}=fixture([{kind:'group',id:'g',disabled:true,body:[invoke]}])
  const clip=copy()
  item.steps.splice(0)
  const old=target.action
  target.action=action(input('other','源'))
  assert.equal(paste(clip).nodes,null)
  target.action=structuredClone(old)
  target.action.inputs[0].name='现名'
  const history=stepHistory()
  history.watch(dest)
  let id=0
  const nodes=copySteps(paste(clip).nodes,()=>String(++id))
  dest.steps.push(...nodes)
  history.record(dest)
  const step=dest.steps[0].body[0]
  assert.deepEqual([dest.steps[0].id,step.id,dest.steps[0].disabled],['1','2',true])
  assert.deepEqual([step.args,step.drafts.action,step.drafts.call],[{现名:'甲'},{现名:'未完成'},[{name:'现名',value:'甲'}]])
  history.move(dest,'undo',items)
  assert.deepEqual(dest.steps,[])
  history.move(dest,'redo',items)
  assert.deepEqual(dest.steps,nodes)
  assert.deepEqual(clip.nodes[0].body[0],invoke)
})

test('caller operands, inline definitions, literals and nested live calls resolve in separate frames',()=>{
  const block={kind:'inline',id:'block',disabled:true,action:action(input('local','源')),
    args:{源:ref('参数.源.id')},body:[call({源:ref('参数.源'),目标:ref('共享.总额.part')}),
      ret({literal:{$var:'共享.总额',tag:1},text:'参数.源'})]}
  block.action.output='共享.总额.code'
  const {item,target,bindings,copy,paste}=fixture([block])
  item.action=action(input('a','源','json'))
  const clip=copy()
  target.action.inputs[0].name='子动作'
  item.action.inputs[0].name='调用方'
  bindings.shared={金额:'S',总额:'new'}
  const [out]=paste(clip,undefined,item).nodes
  assert.deepEqual(out.args,{源:ref('参数.调用方.id')})
  assert.equal(out.action.inputs[0].name,'源')
  assert.equal(out.action.output,'共享.金额.code')
  assert.deepEqual(out.body[0].args,{子动作:ref('参数.源'),目标:ref('共享.金额.part')})
  assert.deepEqual(out.body[1],block.body[1])
  assert.equal(paste(clip).nodes,null)
})

test('shared writes, waits, deletes, feedback and delayed reads preserve field paths and shadowing',()=>{
  const variable=op=>({kind:'variable',id:op,op,scope:'shared',name:'总额',value:ref('共享.总额.part')})
  const result={kind:'tool',id:'save',args:{},saveAs:'共享'}
  const flow={kind:'flow',id:'loop',args:{},branches:{a:[{...result,id:'inner'}],b:[]},
    feedback:{a:'共享.总额',b:'共享.总额.count'}}
  const {bindings,copy,paste}=fixture([variable('set'),variable('wait'),variable('delete'),flow,result,ret(ref('共享.总额'))])
  const clip=copy()
  bindings.shared={现名:'S',总额:'T'}
  const {nodes}=paste(clip)
  assert.deepEqual(nodes.slice(0,3).map(n=>n.name),['现名','现名','现名'])
  assert.deepEqual(nodes[1].value,ref('共享.现名.part'))
  assert.deepEqual(nodes[3].feedback,{a:'共享.总额',b:'共享.现名.count'})
  assert.deepEqual(nodes[5].value,ref('共享.总额'))
  bindings.shared={总额:'T'}
  assert.equal(paste(clip).nodes,null)
})

test('changing the destination branch or whole input object requires renewed review',()=>{
  const {item,dest,copy,paste}=fixture([ret(ref('参数'))])
  item.action=action(input('a','源'),input('b','目标'))
  const clip=copy()
  item.action.inputs.reverse()
  assert.deepEqual(paste(clip,undefined,item).nodes,item.steps)
  item.action.inputs[0].name='新名'
  assert.equal(paste(clip,undefined,item).nodes,null)
  const oldList=dest.steps
  dest.steps=[]
  assert.throws(()=>paste(clip,undefined,dest,oldList),/步骤位置已变化/)
})

test('copying just a read sees shadowing before the selection and before the paste point',()=>{
  const result={kind:'tool',id:'save',args:{},saveAs:'共享'},read=ret(ref('共享.总额'))
  const {dest,copy,paste}=fixture([result,read])
  const clip=copy([read])
  assert.equal(paste(clip).nodes,null)
  dest.steps.push(structuredClone(result))
  assert.deepEqual(paste(clip).nodes,[read])
})

test('shared draft objects are migrated once and removed defaults are surfaced before insertion',()=>{
  const value=ref('共享.总额.id')
  const invoke={...call({源:value}),drafts:{call:[{name:'源',value}]}}
  const {bindings,target,copy,paste}=fixture([invoke])
  target.action.inputs[1].default='原默认'
  const clip=copy()
  bindings.shared={成本:'S'}
  const [node]=paste(clip).nodes
  assert.deepEqual(node.args.源,ref('共享.成本.id'))
  assert.deepEqual(node.drafts.call[0].value,node.args.源)
  target.action.inputs.pop()
  const blocked=paste(clip)
  assert.equal(blocked.nodes,null)
  assert.match(blocked.questions[0].text,/原默认/)
})

test('missing target, old package with new identities, type and default changes cannot silently bind',()=>{
  const {items,target,copy,paste}=fixture([call({源:'甲'})])
  const clip=copy()
  items.pop()
  const missing=paste(clip)
  assert.equal(missing.nodes,null)
  const imported=macro('imported')
  imported.action=action(input('a','源'))
  items.push(imported)
  const choices=new Map([[missing.questions[0].key,'imported']])
  const partial=paste(clip,choices)
  assert.equal(partial.nodes,null)
  choices.set(partial.questions[1].key,'源')
  assert.equal(paste(clip,choices).nodes[0].macroId,'imported')
  items.push(target)
  target.action.inputs[0].type='number'
  assert.equal(paste(clip).nodes,null)
  target.action.inputs[0].type='text'
  target.action.inputs[1].default='乙'
  assert.equal(paste(clip).nodes,null)
  assert.match(definitionIssue(action(input('a','甲'),input('a','乙'))),/标识/)
})

test('an extra argument cannot overwrite a migrated value, including null and prototype keys',()=>{
  const {target,copy,paste}=fixture([call({源:'甲',新:null,['__proto__']:false})])
  const clip=copy()
  target.action.inputs[0].name='新'
  const blocked=paste(clip)
  assert.equal(blocked.nodes,null)
  assert.match(blocked.questions[0].text,/null/)
  const choices=new Map([[blocked.questions[0].key,'新']])
  assert.match(paste(clip,choices).errors.join(''),/多个值/)
  choices.set(blocked.questions[0].key,'新_额外')
  assert.deepEqual(paste(clip,choices).nodes[0].args,{新:'甲',新_额外:null,['__proto__']:false})
  choices.set(blocked.questions[0].key,'目标')
  assert.deepEqual(paste(clip,choices).nodes[0].args,{新:'甲',目标:null,['__proto__']:false})
})
