import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {setImmediate as turn} from 'node:timers/promises'
import {editorState,triggerGate} from '../../packs/macro/editor-state.js'
import {macroFeatures,optionalOperations} from '../../packs/macro/features.js'

function manifest(name){
  const file=new URL('../../packs/'+name+'/plugin.json',import.meta.url)
  return JSON.parse(readFileSync(file,'utf8')).extensions['local.rmt.workbench']
}

const editor=manifest('macro')
const service=manifest('macro-service')
const {contract,provides}=service.runtimeService
const operations=Object.entries(contract.operations)
const required=operations.filter(([,rule])=>!rule.optional).map(([name])=>name)
const desktop=editor.requires.platform.optionalDesktop
const features=(available,caps=desktop)=>macroFeatures({supports:name=>available.has(name)},{desktop:caps})

test('the independently shipped v1 editor only needs core operations and a single initializer',()=>{
  assert.equal(provides.macro,1)
  assert.equal(editor.frontend.requiresServices.macro,provides.macro)
  assert.equal(editor.frontend.initializesServices.macro,contract.initializer)
  assert.deepEqual(contract.requires,['macro.v1'])
  assert.deepEqual(editor.frontend.requiresServices,{macro:1})
  assert.equal(editor.frontend.uses?.ai,undefined)
  assert.deepEqual(editor.frontend.uses,{pluginagent:1})
  assert.deepEqual(editor.frontend.servicePermissions,{
    macro:['macro.v1','macro.assistance','macro.disclose','macro.recordingDrafts'],
    pluginagent:['pluginagent.macro','pluginagent.macroModel']
  })
  assert.deepEqual(new Set(editor.frontend.requiredOperations.macro),new Set(required))
  assert.ok(service.requires.capabilities.includes('services.shapes.v2'))
  const minimal=features(new Set(required))
  for(const key of Object.keys(optionalOperations))assert.equal(minimal[key],false,key)
  for(const op of ['run','stop','stopAll','put','writeStatus','backupDraft']){
    assert.ok(required.includes(op),op)
  }
})

test('可选 Agent 分开授予本机建议和逐次外发，宏工作区无项目权限',()=>{
  const {contract}=manifest('plugin-agent').runtimeService
  assert.equal(contract.contractId,'rmt.pluginagent/v1')
  const {operations}=contract
  const [local,model]=editor.frontend.servicePermissions.pluginagent
  const allowed=permission=>Object.keys(operations).filter(name=>
    (operations[name].requires??contract.requires).includes(permission)).sort()
  assert.deepEqual(allowed(local),['macroDraft','macroExplain'])
  assert.deepEqual(allowed(model),['macroCancel','macroPreview','macroSend'])
  assert.equal(operations.macroSend.approval.kind,'prepared')
  assert.equal(operations.macroSend.approval.from,'macroPreview')
  assert.deepEqual(Object.keys(operations.macroSend.params.properties),['ticket'])
  assert.deepEqual(Object.keys(operations.macroExplain.params.properties),['state'])
})

test('only optional assistance needs the extra scope and capture keeps a separate native review',()=>{
  const assistance=['advisors','suggest','adoptSuggestion','cancelSuggestion','captureSuggestion']
  const remote=['externalAdvisors','prepareSuggestion','sendSuggestion']
  const authorizedBy=scope=>new Set(operations.filter(([,rule])=>rule.requires?.includes(scope)).map(([op])=>op))
  assert.deepEqual(authorizedBy('macro.disclose'),new Set(remote))
  assert.deepEqual(authorizedBy('macro.assistance'),new Set([...assistance,...remote]))
  for(const name of [...assistance,...remote]){
    const rule=contract.operations[name]
    assert.equal(rule.optional,true)
    assert.deepEqual(rule.requires,['macro.v1','macro.assistance',...remote.includes(name)?['macro.disclose']:[]])
    assert.ok(rule.params&&rule.result&&!rule.write&&!rule.delegation)
    assert.equal(rule.runAuthority,undefined)
  }
  const approval=contract.operations.captureSuggestion.approval
  assert.equal(approval.kind,'action')
  assert.equal(approval.field,'scope')
  assert.equal(approval.target,'windowTitle')
  assert.deepEqual(Object.keys(approval.choices).sort(),['desktop','foreground','window'])
  assert.ok(service.requires.capabilities.includes('services.callerScope.v1'))
  assert.ok(service.requires.capabilities.includes('services.prepared.v1'))
  const send=contract.operations.sendSuggestion
  assert.equal(send.approval.kind,'prepared')
  assert.equal(send.approval.from,'prepareSuggestion')
  assert.deepEqual(send.params,{type:'object',properties:{ticket:{type:'string'}},required:['ticket'],maxProperties:1})
  assert.deepEqual(send.result,contract.operations.suggest.result)
  assert.deepEqual(contract.operations.prepareSuggestion.params,contract.operations.suggest.params)
  assert.equal(service.runtimeService.links.macroAssistant.contractId,'rmt.macro-assistance/v1')
  assert.deepEqual(service.runtimeService.links.macroAssistant.operations,['advisors','suggest'])
})

test('losing an optional operation disables only the UI actions that depend on it',()=>{
  const all=new Set(operations.map(([name])=>name))
  for(const op of new Set(Object.values(optionalOperations).flat())){
    assert.equal(contract.operations[op].optional,true,op)
    const subset=new Set(all)
    subset.delete(op)
    const reduced=features(subset)
    for(const [key,deps] of Object.entries(optionalOperations)){
      assert.equal(reduced[key],!deps.includes(op),op+' / '+key)
    }
  }
  const noDesktop=features(all,[])
  for(const key of ['recording','controlPicker','locate','filePicker','imagePicker','capture']){
    assert.equal(noDesktop[key],false,key)
  }
  for(const key of ['versions','catalog','debug','repair','editTrust'])assert.equal(noDesktop[key],true,key)
})

test('a legacy ready reply never enables a second trigger scheduler',async()=>{
  const calls=[]
  let disabled=0
  const send=triggerGate({
    async request(method,input){calls.push([method,input]);return null},
    unsupported(){disabled++},report:assert.fail
  })
  send('saved',false)
  await turn()
  send('draft',true,'example')
  send('saved',false)
  await turn()
  assert.equal(disabled,1)
  assert.deepEqual(calls,[['macro.ready',{revision:'saved',blocked:false}]])
})

test('an uncertain restore cannot apply a stale result or issue a second write',async()=>{
  const calls=[],messages=[],applied=[]
  const operationId=crypto.randomUUID()
  const serviceReply=[{state:'unknown'},
    {state:'committed',current:false,method:'macro.restore',object:'library',
      baseRevision:'before',revision:'after',digest:'after'}]
  const state=editorState({
    async request(method,input){
      calls.push([method,input])
      if(method==='macro.restore')throw Object.assign(Error('timeout'),{code:'writeUnknown'})
      assert.equal(method,'macro.writeStatus')
      return serviceReply.shift()
    },
    uuid:()=>operationId,library:()=>({version:1,items:[]}),onChange(){},
    onSaved:value=>applied.push(value),report:message=>messages.push(message)
  })
  state.open('before')
  await assert.rejects(state.stage('macro.restore',{id:'backup'},value=>applied.push(value)))
  assert.equal(state.unknown,true)
  assert.equal(await state.persist(),false)
  assert.equal(state.conflict,true)
  assert.equal(state.revision,'before')
  assert.deepEqual(applied,[])
  assert.equal(messages.length,2)
  assert.deepEqual(calls,[
    ['macro.restore',{id:'backup',revision:'before',referenceVersion:2,operationId}],
    ['macro.writeStatus',{operationId}],
    ['macro.writeStatus',{operationId}]
  ])
})
