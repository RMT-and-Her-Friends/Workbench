import test from 'node:test'
import assert from 'node:assert/strict'
import {updateServiceContracts,serviceContract,canSubscribe,hasServiceContract} from '../sdk/platform/service-contracts.js'

test('service rules follow the current unambiguous provider and its version',()=>{
  const catalog={enabled:true,runtimeService:{provides:{example:2},contract:{
    requires:['example.read'],operations:{publish:{write:true,timeout:8000}}
  }}}
  updateServiceContracts([catalog,{...catalog,enabled:false}])
  assert.equal(canSubscribe('example',2),false)
  assert.equal(canSubscribe('example',1,['example.read']),false)
  assert.equal(canSubscribe('example',2,['example.read']),true)
  assert.deepEqual(serviceContract('example','publish'),{write:true,timeout:8000})
  assert.equal(serviceContract('example','constructor').write,false)
  for(const list of [[catalog,catalog],[]]){
    updateServiceContracts(list)
    assert.equal(hasServiceContract('example'),false)
    assert.equal(canSubscribe('example',2,['example.read']),false)
    assert.deepEqual(serviceContract('example','publish'),{write:false,timeout:undefined})
  }
})
