import test from 'node:test'
import assert from 'node:assert/strict'
import {checkBoundaries} from '../tools/check-service-boundaries.mjs'

function workspace(){
  const packages=['workbench','macro-service','ai-service','protocol','runtime',
    'service-contract','tool-contract','tool-executor','service-sdk'].map(n=>({name:'rmt-'+n,dependencies:[]}))
  const link=(from,name,kind=null)=>packages.find(p=>p.name==='rmt-'+from).dependencies.push({name,kind})
  link('workbench','rmt-macro-service','dev')
  link('ai-service','rmt-runtime')
  link('macro-service','rmt-tool-executor')
  return {packages,link}
}

test('integration tests can use a service but a production or build dependency cannot',()=>{
  const {packages,link}=workspace()
  checkBoundaries(packages)
  link('workbench','rmt-ai-service','build')
  assert.throws(()=>checkBoundaries(packages),/rmt-workbench → rmt-ai-service/)
})
test('reject indirect links to the UI and cross-service implementation imports',()=>{
  const {packages,link}=workspace()
  link('runtime','wry')
  assert.throws(()=>checkBoundaries(packages),/rmt-ai-service → rmt-runtime → wry/)
  link('macro-service','rmt-ai-service')
  assert.throws(()=>checkBoundaries(packages),/rmt-macro-service → rmt-ai-service/)
})
