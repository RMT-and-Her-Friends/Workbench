import test from 'node:test'
import assert from 'node:assert/strict'
import {actionCatalog} from '../../packs/macro/action-catalog.js'

test('provider metadata cannot grant access or retarget a stale editor action',()=>{
  const spec={definition:'current',plugin:'me',approval:true,blocked:true,
    parameters:{properties:{_flow:{type:'object'},value:{}},required:['_flow','value']}}
  const binding={definition:'current',macroDefinition:'v2:example',plugin:'other',approval:false,blocked:false,flow:{loop:true}}
  const projected=actionCatalog([spec],[binding])
  assert.deepEqual(projected.tools,[])
  assert.deepEqual(projected.flows,[{...spec,macroDefinition:binding.macroDefinition,flow:binding.flow,
    parameters:{properties:{value:{}},required:['value']}}])
  assert.deepEqual(spec.parameters.required,['_flow','value'])
  for(const stale of [[],[binding,binding],[{...binding,definition:'stale'}]])
    assert.deepEqual(actionCatalog([spec],stale),{tools:[],flows:[]})
})
