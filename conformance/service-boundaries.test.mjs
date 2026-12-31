import test from 'node:test'
import assert from 'node:assert/strict'
import {checkBoundaries} from '../tools/check-service-boundaries.mjs'
import {servicePackages as current} from '../tools/service-packages.mjs'
import {readFileSync} from 'node:fs'
const servicePackages=[...current,...JSON.parse(readFileSync(new URL('./previous-ai.json',import.meta.url))).services]

function workspace(){
  const packages=['workbench',...servicePackages.map(id=>id.slice(4)),'model-transport','protocol','runtime',
    'service-contract','tool-contract','tool-executor','service-sdk'].map(n=>({name:'rmt-'+n,dependencies:[]}))
  const link=(from,name,kind=null)=>packages.find(p=>p.name==='rmt-'+from).dependencies.push({name,kind})
  link('ai-service','rmt-runtime')
  link('macro-service','rmt-tool-executor')
  return {packages,link}
}

test('the host needs no service implementation even in tests and build scripts',()=>{
  for(const target of [...servicePackages,'rmt-model-transport'])for(const kind of [null,'dev','build']){
    const {packages,link}=workspace()
    checkBoundaries(packages)
    link('workbench',target,kind)
    assert.throws(()=>checkBoundaries(packages),new RegExp('rmt-workbench → '+target))
  }
})
test('reject indirect links to the UI and cross-service implementation imports',()=>{
  const {packages,link}=workspace()
  link('runtime','wry')
  assert.throws(()=>checkBoundaries(packages),/rmt-ai-service → rmt-runtime → wry/)
  link('macro-service','rmt-ai-service')
  assert.throws(()=>checkBoundaries(packages),/rmt-macro-service → rmt-ai-service/)
})
