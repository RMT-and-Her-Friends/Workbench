import test from 'node:test'
import assert from 'node:assert/strict'
import {policyOptions,scoped,policyLabels,sources} from '../../ui/kit/ui-source-policy.js'
import {migrationRows} from '../../packs/macro/tool-policies.js'

const plugin = {
  name:'rmt-files', enabled:true, stamp:'stamp', policy:'approve',
  policies:{chat:{policy:'approve'},macro:{policy:'prompt'},recording:{policy:'writes'},view:{policy:'auto'}},
}
const read = {
  plugin:plugin.name, server:'files', rawName:'read_file', policyKey:'read', definition:'a', legacyApproval:true,
  policy:'approve',approval:false,
  policies:{chat:{policy:'approve',approval:false},macro:{policy:'inherit',approval:true},
    recording:{policy:'prompt',approval:true},view:{policy:'inherit',approval:false}},
}
const write = {...read,rawName:'write_file',policyKey:'write',definition:'b'}
const defaults = {plugin:plugin.name,stamp:'stamp',mode:'writes'}
const exception = {...defaults,tool:'read',definition:'a',mode:'approve'}
const plugins = new Map([[plugin.name,plugin]])

test('source defaults, inherited tool status and global bans are independent',()=>{
  const macro = policyOptions(plugin,read,'macro')
  assert.equal(macro.current,'inherit')
  assert.equal(macro.options.inherit,'继承 · 询问')
  assert.match(macro.title,/每次询问/)
  assert.equal(policyOptions(plugin,read,'view').options.inherit,'继承 · 允许')
  assert.equal(policyOptions(plugin,read,'recording').current,'prompt')
  assert.equal(scoped(read,'macro').approval,true)
  assert.equal(read.approval,false)
  assert.equal(policyOptions(plugin,undefined,'recording').current,'writes')
  assert.equal(policyOptions(plugin,read,'chat').current,'approve')
  assert.ok(!Object.hasOwn(macro.options,'deny'))
  const blocked = {...read,globalDeny:true}
  assert.equal(policyOptions(plugin,blocked,'chat').disabled,true)
  assert.equal(policyOptions(plugin,blocked,'chat').current,'approve')
  const global = policyOptions(plugin,blocked,'global')
  assert.equal(global.current,'deny')
  assert.equal(global.disabled,false)
  assert.deepEqual(Object.keys(global.options),['inherit','deny'])
  assert.ok(policyOptions({...plugin,globalDeny:true},read,'macro').disabled)
  assert.equal(policyOptions({...plugin,globalDeny:true},read,'global').current,'inherit')
})

test('service labels are bound to enabled callers and cannot impersonate another provider',()=>{
  const domain={id:'test',set:'interactive',label:'交互工具',service:'sample',caller:'first',callerStamp:'v1'}
  const second={...domain,id:'other',service:'unrelated',caller:'second'}
  const service={name:'first',stamp:'v1',enabled:true,runtimeService:{provides:{sample:1},contract:{
    toolSets:{selected:'interactive'},policySources:{interactive:{label:'自定义'},unknown:{label:'额外权限'}}
  }}}
  const unrelated={...service,name:'second',runtimeService:{provides:{unrelated:1},contract:{
    toolSets:{custom:'interactive'},policySources:{interactive:{label:'自定义'}}
  }}}
  policyLabels([domain,second],[service,unrelated])
  assert.deepEqual(Object.entries(sources),[['test','自定义 · first'],['other','自定义 · second']])
  for(const providers of [[],[{...service,enabled:false}],[service,service],[{...service,stamp:'v2'}],[unrelated]]){
    policyLabels([domain],providers)
    assert.deepEqual(Object.entries(sources),[['test','交互工具 · first']])
  }
  policyLabels([],[])
  assert.deepEqual(Object.entries(sources),[])
  assert.equal(scoped(read,'unknown').blocked,true)
})

const macro = (id,steps,triggers=[])=>({kind:'macro',id,name:id,steps,triggers})
const timer = {kind:'interval',enabled:true}
const action = ({plugin,server,rawName})=>({kind:'tool',plugin,server,rawName})
test('migration separates tool exceptions from plugin defaults and follows only active paths',()=>{
  const items = [
    macro('root',[{kind:'call',macroId:'child'},{...action(write),disabled:true}],[timer]),
    macro('child',[{kind:'call',macroId:'root'},action(read),action(read)]),
    macro('probe',[],[{enabled:true,kind:'poll',node:action(write)}]),
    macro('inactive',[action(read)],[{...timer,enabled:false}]),
    macro('other',[{...action(read),server:'other'}],[timer]),
    macro('disabled',[{kind:'call',macroId:'child',disabled:true}],[timer]),
  ]
  const [all,one] = migrationRows([defaults,exception],plugins,[read,write],items)
  assert.deepEqual([...one.affected],[items[0]])
  assert.deepEqual([...all.affected],[items[2]])
  assert.ok(one.valid && all.valid)
  const [safe] = migrationRows([exception],plugins,[{...read,legacyApproval:false}],items)
  assert.equal(safe.affected.size,0)
})

test('obsolete, removed and disabled entries cannot retain old permissions',()=>{
  for (const [p,t] of [[{...plugin,stamp:'new'},read],[plugin,{...read,definition:'new'}],
    [{...plugin,enabled:false},read],[plugin,write],[null,read]]) {
    const [row] = migrationRows([exception],new Map([[plugin.name,p]]),[t],[])
    assert.equal(row.valid,false)
  }
})

test('same-use grants on sibling channels show separate origins even with identical display labels',()=>{
  const names=['measure','export']
  const domains=names.map(channel=>({id:channel,channel,endpoint:{service:channel},
    set:'interactive',label:'交互工具',caller:'instruments',callerStamp:'v1'}))
  const service={name:'instruments',stamp:'v1',enabled:true,runtimeService:{
    provides:{measure:1,export:2},channels:Object.fromEntries(names.map(id=>[id,
      {contract:{policySources:{interactive:{label:'测量工具'}}}}]))}}
  try{
    policyLabels(domains,[service])
    assert.deepEqual(Object.values(sources),['测量工具 · instruments / measure','测量工具 · instruments / export'])
  }finally{policyLabels([],[])}
})
