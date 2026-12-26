// A job-level continue-on-error can mask the job conclusion. Check the
// individual steps, including setup and cleanup, before accepting a run.
import {execFileSync} from 'node:child_process'
import {appendFileSync} from 'node:fs'
import {pathToFileURL} from 'node:url'

const required=['npm ci','npm test','npm run build','npm run test:mcp -- --debug']
const platforms=['windows-latest','ubuntu-24.04','macos-15-intel']

export function classify(job,annotations) {
  if(job?.status!=='completed'||!Array.isArray(job.steps))return 'failure'
  if(job.steps.length){
    const ok=job.conclusion==='success' &&
      job.steps.every(step=>['success','skipped'].includes(step.conclusion)) &&
      required.every(cmd=>job.steps.some(step=>step.name==='Run '+cmd && step.conclusion==='success'))
    return ok?'success':'failure'
  }
  if(job.runner_id!==0 || job.runner_name || !['cancelled','failure'].includes(job.conclusion))return 'failure'
  const notes=annotations(job)
  const errors=notes.filter(n=>n.annotation_level==='failure')
  if(errors.length===1 && /not acquired by Runner of type hosted/i.test(errors[0].message) &&
     notes.some(n=>n.annotation_level==='notice' && /capacity constraints/i.test(n.message)))return 'capacity'
  return 'failure'
}

function main(){
  const {GITHUB_REPOSITORY:repo,GITHUB_RUN_ID:run,GITHUB_STEP_SUMMARY:summary}=process.env
  const api=endpoint=>JSON.parse(execFileSync('gh',['api','repos/'+repo+'/'+endpoint],{encoding:'utf8'}))
  const {jobs}=api('actions/runs/'+run+'/jobs?filter=latest&per_page=100')
  const annotations=job=>{
    const id=new URL(job.check_run_url).pathname.split('/').pop()
    if(!/^\d+$/.test(id))throw Error('Missing check run ID')
    return api('check-runs/'+id+'/annotations?per_page=100')
  }
  let passed=0
  for(const platform of platforms){
    const matches=jobs.filter(job=>job.name==='unit ('+platform+')')
    const result=matches.length===1?classify(matches[0],annotations):'failure'
    const label={success:'通过',capacity:'未运行，GitHub 托管运行器容量不足',failure:'失败或无法核实执行结果'}[result]
    if(result==='success')passed++
    if(result==='failure')process.exitCode=1
    const line=platform+' · '+label
    console.log(({success:'',capacity:'::warning::',failure:'::error::'})[result]+line)
    if(summary)appendFileSync(summary,'- '+line+'\n')
  }
  if(!passed)throw Error('没有平台实际完成测试。')
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href)main()
