import test from 'node:test'
import assert from 'node:assert/strict'
import {removalPlan,idleAfter,readyToRemove} from '../../packs/workbench/views/plugin-removal.js'

const contract={service:'meter',version:1,publisher:'sample.lab',contractId:'meter'}
const provider=(name,offers=[contract])=>({name,stamp:name+'-1',enabled:true,installedScope:{needs:[],offers}})
const client=(name,needs)=>({...provider(name,[]),enabled:false,installedScope:{needs,offers:[]}})
const bound=(p,need=contract)=>({...need,selected:{plugin:p.name,stamp:p.stamp}})

test('同契约只核对指定安装，停用和未启用的服务通道仍保留引用',()=>{
  const north=provider('north'),south=provider('south')
  const old=client('old',[bound(north),bound(north)])
  const peer=client('peer',[{...bound(north),channel:'relay',required:false}])
  const other=client('other',[bound(south),bound({...north,stamp:'previous'}),contract])
  const all=[old,peer,other,north,south]
  const plan=removalPlan(all,old)
  assert.equal(plan.dependencies.length,1)
  assert.equal(plan.dependencies[0].name,'north')
  assert.deepEqual(plan.dependencies[0].users.map(p=>p.name),['peer'])
  assert.deepEqual(idleAfter(all.slice(1),plan),[])
  const last=removalPlan(all.slice(1),peer)
  assert.deepEqual(idleAfter(all.slice(2),last),[north])
})

test('按整个插件的声明核对多通道引用，不把同包服务和同名不同版本当成可清理项',()=>{
  const send={...contract,service:'export',contractId:'send'}
  const pair=provider('pair',[contract,send])
  const peer=client('peer',[bound(pair,send)])
  const app=client('app',[bound(pair),bound(provider('v2')),bound(provider('wrong')),bound(provider('app'))])
  app.installedScope.offers=[contract]
  const plan=removalPlan([app,pair,peer,provider('v2',[{...contract,version:2}]),
    provider('wrong',[{...contract,publisher:'other.lab'}])],app)
  assert.deepEqual(plan.dependencies.map(p=>p.name),['pair'])
  assert.deepEqual(plan.dependencies[0].users.map(p=>p.name),['peer'])
  assert.deepEqual(removalPlan([peer,{...pair,enabled:false}],pair).consumers.map(p=>p.name),['peer'])
})

test('无显式绑定的界面与本机依赖按各自声明核对，预装包不建议清理',()=>{
  const ui=provider('viewer',[])
  ui.installedScope.uiProvides={show:1}
  const need={service:'show',version:1,publisher:null,contractId:null}
  const local={...provider('tools',[need]),bundled:true}
  const app=client('app',[need])
  const native=client('native',[{...need,native:true}])
  const plan=removalPlan([app,ui,local],app)
  assert.deepEqual(idleAfter([ui,local],plan),[ui])
  assert.deepEqual(removalPlan([native,ui,local],native).dependencies.map(p=>p.name),['tools'])
})

test('新引用、安装更换、绑定记录损坏或旧宿主缺少完整声明时不建议清理',()=>{
  const p=provider('north'),first=client('first',[bound(p)]),other=client('other',[bound(p)])
  const plan=removalPlan([first,p],first)
  for(const current of [[p,other],[{...p,stamp:'next'}],[p,{name:'missing'}],[p,{installedScope:{unavailable:true}}]])
    assert.deepEqual(idleAfter(current,plan),[])
  assert.equal(removalPlan([first,p,{name:'missing'}],first).unknown,true)
  for(const changes of [{stamp:'next'},{enabled:true},{bundled:true}])
    assert.throws(()=>removalPlan([{...first,...changes},p],first))
})

test('卸载前要求任务、请求和停用等待均已结束，历史引用只提示',()=>{
  const clear={running:[],items:['history'],services:[]}
  assert.ok(readyToRemove(clear))
  assert.equal(readyToRemove(null),false)
  assert.equal(readyToRemove({...clear,running:['active']}),false)
  for(const change of [{calls:1},{tasks:[{}]},{drain:{phase:'waiting'}}])
    assert.equal(readyToRemove({...clear,services:[{tasks:[],...change}]}),false)
})
