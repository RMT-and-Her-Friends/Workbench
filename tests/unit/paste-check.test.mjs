import test from 'node:test'
import assert from 'node:assert/strict'
import {pasteWarnings} from '../../packs/macro/paste-check.js'

const ref=$var=>({$var})
const tool=(saveAs,...paths)=>({kind:'tool',saveAs,args:{data:paths.map(ref)}})
const use=(...paths)=>tool('',...paths)
const variable=(scope,name,op='set')=>({kind:'variable',scope,name,op,value:1})
const branch=(then,otherwise=[])=>({kind:'if',left:'参数.条件',then,else:otherwise})
const action=(...keys)=>({inputs:keys.map(name=>({name}))})
const flow=body=>({kind:'flow',args:{},branches:{body},itemAs:'本轮',rawName:'repeat'})
const group=body=>({kind:'group',body,collapsed:true})
const options={isLoop:n=>n.rawName==='repeat'}
const check=(steps,nodes,list=steps,index=list.length)=>pasteWarnings({steps,action:action('条件')},list,index,nodes,options)
const names=warnings=>warnings.map(message=>message.match(/「([^」]+)」/)[1])

test('while allows nested jumps, checks its condition and hides body results',()=>{
  const loop={kind:'while',left:'来源',op:'lt',right:ref('上限'),body:[tool('本轮'),{kind:'continue'}]}
  assert.deepEqual(names(check([tool('来源')],[loop,use('本轮')])),['上限','本轮'])
  assert.deepEqual(check([loop],[{kind:'break'}],loop.body,0),[])
})

test('only preceding enabled outputs and declared parameters resolve, warnings never modify either list',()=>{
  const steps=[tool('之前'),{...tool('禁用'),disabled:true},tool('之后')]
  const nodes=[use('之前.id','参数.条件.0','之后','禁用','参数.其他.值','之后.字段'),{...use('跳过'),disabled:true}]
  const before=structuredClone({steps,nodes})
  assert.deepEqual(names(check(steps,nodes,steps,2)),['之后','禁用','参数.其他'])
  assert.deepEqual({steps,nodes},before)
})

test('check actual bindings, not plain text, locator data, or JSON literals',()=>{
  const nodes=[{kind:'tool',args:{s:'参数.文本',literal:{$var:'普通文本',tag:1},nested:[{value:ref('缺少.字段')}]}},
    {kind:'target',locators:[{args:{a:ref('定位器')}}]}, {kind:'task',taskId:ref('任务')},
    {...branch([]),left:'左侧',right:ref('右侧')},{kind:'return',value:ref('返回')}]
  assert.deepEqual(names(check([],nodes)),['缺少','任务','左侧','右侧','返回'])
})

test('pasted outputs become available in order and collisions are advisory',()=>{
  const nodes=[use('结果'),tool('结果'),tool('已有','结果.id'),tool('结果'),use('结果')]
  const warnings=check([tool('已有')],nodes)
  assert.deepEqual(names(warnings),['结果','已有','结果'])
  assert.match(warnings[1],/覆盖/)
  assert.match(warnings[2],/覆盖/)
})

test('scoped writes, reads, deletions and variable operands use separate namespaces',()=>{
  const steps=[variable('local','数'),variable('macro','数'),variable('shared','数')]
  const nodes=[use('局部.数.x','宏.数','共享.数'),variable('local','数','delete'),
    {...variable('local','数','read'),saveAs:'读取值'},use('读取值','数','共享.会话'),
    {...variable('macro','数','compareSet'),expected:ref('期待值'),value:ref('新值')},
    variable('macro','总数','add'),use('宏.总数'),variable('shared','数')]
  const warnings=check(steps,nodes)
  assert.deepEqual(names(warnings),['局部.数','数','共享.会话','新值','期待值','共享.数'])
  assert.match(warnings[2],/会话/)
  assert.match(warnings.at(-1),/覆盖/)
})

test('if results must reach the insertion point on all continuing paths, locals stay in branches',()=>{
  const yes=[tool('两边'),tool('单边'),variable('local','分支'),variable('macro','保留')]
  const no=[tool('两边')]
  const steps=[branch(yes,no),branch([{kind:'return'}],[tool('继续')])]
  const nodes=[use('两边','单边','局部.分支','宏.保留','继续')]
  assert.deepEqual(names(check(steps,nodes)),['单边','局部.分支'])
  assert.deepEqual(names(check([],[...steps,...nodes])),['单边','局部.分支'])
  assert.deepEqual(names(check(steps,[use('单边','宏.保留')],no)),['单边','宏.保留'])
  assert.deepEqual(check(steps,[use('单边','局部.分支')],yes),[])
})

test('flow item, probe, feedback and loop control are checked in their own scopes',()=>{
  const body=[tool('临时','本轮.index')]
  const loop={...flow(body),probe:use('探测'),feedback:{body:'临时.id'},saveAs:'完成'}
  const steps=[tool('外层'),loop]
  assert.deepEqual(check(steps,[use('外层','本轮','临时'),{kind:'continue'}],body),[])
  assert.deepEqual(names(check([],[loop,use('本轮','临时','完成')])),['探测','本轮','临时'])
  assert.deepEqual(names(check([],[{...loop,feedback:{body:'未知'}}])),['探测','未知'])
  assert.deepEqual(names(check([],[{kind:'break'}])),['跳出循环'])
  assert.deepEqual(check([],[flow([variable('macro','次数'),{kind:'break'}]),use('宏.次数')]),[])
})

test('catch sees the error and previous macro writes, finally cannot see catch locals',()=>{
  const guard={kind:'try',body:[tool('结果'),variable('macro','上次')],catch:[variable('shared','记录')],finally:[]}
  const nodes=[use('错误.message','结果','宏.上次','共享.记录')]
  assert.deepEqual(names(check([guard],nodes,guard.catch,0)),['结果','共享.记录'])
  assert.deepEqual(names(check([guard],nodes,guard.finally)),['错误','结果'])
  assert.deepEqual(names(check([],[guard,...nodes])),['错误','结果'])
})

test('grouped steps share the insertion scope, including locals, jumps and catch reachability',()=>{
  const comment={kind:'comment',note:'局部.缺失'}
  const body=[comment,variable('local','数'),tool('结果','局部.数')]
  const steps=[group([group(body)]),{...group([tool('禁用')]),disabled:true}]
  assert.deepEqual(names(check(steps,[use('局部.数','结果','禁用')])),['禁用'])
  assert.deepEqual(names(check([],[...steps,use('局部.数','结果','禁用')])),['禁用'])
  assert.deepEqual(names(check(steps,[group([tool('结果','局部.数')])],body)),['结果'])
  const skip=group([{kind:'continue'},use('未执行')])
  assert.deepEqual(check([flow(steps)],[use('本轮','结果'),skip],body),[])
  assert.deepEqual(names(check([],[skip,use('未执行')])),['继续循环'])
  const guard={kind:'try',body:[group([{kind:'return'}])],catch:[group([comment])],finally:[]}
  assert.deepEqual(check([],[guard,use('未执行')]),[])
})

test('inline evaluates arguments outside, isolates parameters and loop context, and shares session values',()=>{
  const body=[tool('内部','外部','宏.值','共享.值','参数.传入','参数.默认','参数.条件')]
  const inline={kind:'inline',args:{传入:ref('外部')},body,action:{...action('默认'),output:'内部'},saveAs:'返回'}
  const prefix=[tool('外部'),variable('macro','值'),variable('shared','值')]
  assert.deepEqual(names(check(prefix,[inline,use('返回','内部')])),['外部','宏.值','参数.条件','内部'])
  const steps=[...prefix,flow([inline])]
  assert.deepEqual(names(check(steps,[use('本轮','内部','共享.值','参数.传入'),{kind:'continue'}],body)),['本轮','继续循环'])
})
