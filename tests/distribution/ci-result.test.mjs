import assert from 'node:assert/strict'
import test from 'node:test'
import {classify} from '../../tools/ci-result.mjs'

const empty={status:'completed',conclusion:'cancelled',runner_id:0,runner_name:'',steps:[]}
const capacity=[
  {annotation_level:'failure',message:'The job was not acquired by Runner of type hosted even after multiple attempts'},
  {annotation_level:'notice',message:'Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.'}
]
test('only an unassigned job with explicit hosted capacity evidence can be skipped',()=>{
  assert.equal(classify(empty,()=>capacity),'capacity')
  for(const notes of [[],capacity.slice(0,1),capacity.slice(1),[...capacity,{annotation_level:'failure',message:'billing'}]]){
    assert.equal(classify(empty,()=>notes),'failure')
  }
  for(const change of [{runner_id:17},{runner_name:'hosted'},{conclusion:'timed_out'},{steps:[{conclusion:'cancelled'}]}]){
    assert.equal(classify({...empty,...change},()=>capacity),'failure')
  }
  assert.equal(classify(undefined),'failure')
})
test('a successful job conclusion cannot mask failed, skipped or missing tests',()=>{
  const steps=['npm ci','npm test','npm run build','npm run test:mcp -- --debug'].map(cmd=>({name:'Run '+cmd,conclusion:'success'}))
  const job={status:'completed',conclusion:'success',steps}
  assert.equal(classify(job),'success')
  for(const conclusion of ['failure','skipped','cancelled','timed_out']){
    assert.equal(classify({...job,steps:steps.with(1,{...steps[1],conclusion})}),'failure')
  }
  assert.equal(classify({...job,steps:steps.slice(0,3)}),'failure')
  assert.equal(classify({...job,steps:[...steps,{name:'cleanup',conclusion:'failure'}]}),'failure')
})
