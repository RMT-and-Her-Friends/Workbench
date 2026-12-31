import test from 'node:test'
import assert from 'node:assert/strict'
import {checkBoundaries} from '../../tools/check-service-boundaries.mjs'
import {servicePackages as current} from '../../tools/service-packages.mjs'
const servicePackages=[...current,'rmt-sample-service']

function workspace(){
  const packages=['workbench',...servicePackages.map(id=>id.slice(4)),'macro-assistance','protocol','runtime',
    'service-contract','tool-contract','tool-executor','service-sdk'].map(n=>({name:'rmt-'+n,dependencies:[]}))
  const link=(from,name,kind=null)=>packages.find(p=>p.name==='rmt-'+from).dependencies.push({name,kind})
  link('sample-service','rmt-runtime')
  link('macro-service','rmt-tool-executor')
  return {packages,link}
}

test('the host needs no service implementation even in tests and build scripts',()=>{
  for(const target of [...servicePackages,'rmt-macro-assistance'])for(const kind of [null,'dev','build']){
    const {packages,link}=workspace()
    checkBoundaries(packages,servicePackages)
    link('workbench',target,kind)
    assert.throws(()=>checkBoundaries(packages,servicePackages),new RegExp('rmt-workbench → '+target))
  }
})
test('reject indirect links to the UI and cross-service implementation imports',()=>{
  const {packages,link}=workspace()
  link('runtime','wry')
  assert.throws(()=>checkBoundaries(packages,servicePackages),/rmt-sample-service → rmt-runtime → wry/)
  link('macro-service','rmt-sample-service')
  assert.throws(()=>checkBoundaries(packages,servicePackages),/rmt-macro-service → rmt-sample-service/)
})
