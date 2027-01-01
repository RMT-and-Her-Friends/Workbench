import assert from 'node:assert/strict'
import test from 'node:test'
import {readFileSync} from 'node:fs'
import {reviewState,eligible,protectedMain,refresh,enableAuto} from '../../tools/codex-review.mjs'

const sha='a'.repeat(40)
const bot={__typename:'Bot',login:'chatgpt-codex-connector',databaseId:199175422}
const clean={commit_sha:sha,status:'completed',has_any_findings:false,has_unresolved_findings:false}
function summary(change={}){
  const data={code_review:{...clean,...change},security_review:clean}
  return {
    author:bot,editor:bot,lastEditedAt:'2026-12-31T12:00:00Z',isMinimized:false,
    body:'<!-- codex-pull-request-review-summary -->\n<!-- codex-review-state:v1 '+JSON.stringify(data)+' -->\n✅ Completed'
  }
}

test('only the Codex bot may publish or edit a visible review summary',()=>{
  const comment=summary()
  assert.equal(reviewState(comment,sha),'success')
  assert.equal(reviewState({...comment,editor:null,lastEditedAt:null},sha),'success')
  for(const actor of [{...bot,databaseId:1},{...bot,__typename:'User'},{...bot,login:'other'}]){
    for(const field of ['author','editor']){
      assert.notEqual(reviewState({...comment,[field]:actor},sha),'success',field)
    }
  }
  assert.notEqual(reviewState({...comment,editor:null},sha),'success')
  assert.notEqual(reviewState({...comment,isMinimized:true},sha),'success')
})

test('only a completed code review with both findings flags clear covers the current head',()=>{
  assert.notEqual(reviewState(summary(),'b'.repeat(40)),'success')
  for(const change of [
    {commit_sha:undefined},{status:'running'},{status:'failed'},
    {has_any_findings:true},{has_any_findings:null},{has_any_findings:undefined},
    {has_unresolved_findings:true},{has_unresolved_findings:'false'},{has_unresolved_findings:undefined}
  ]){
    assert.notEqual(reviewState(summary(change),sha),'success',Object.keys(change)[0])
  }
  const {body}=summary()
  for(const invalid of ['✅ Completed',body.replace('v1','v2'),body.replace('{','?')]){
    assert.notEqual(reviewState({...summary(),body:invalid},sha),'success')
  }
})

test('auto-merge requires a ready same-repository member PR with write access to main',()=>{
  const repo='RMT-and-Her-Friends/Workbench'
  const pr={state:'open',draft:false,base:{ref:'main'},head:{repo:{full_name:repo}},
    user:{type:'User'},author_association:'MEMBER'}
  for(const permission of ['write','maintain','admin'])assert.equal(eligible(pr,repo,permission),true)
  assert.equal(eligible({...pr,author_association:'OWNER'},repo,'admin'),true)
  assert.equal(eligible({...pr,author_association:'COLLABORATOR'},repo,'admin'),true)
  assert.equal(eligible({...pr,author_association:'COLLABORATOR'},repo,'maintain'),false)
  for(const change of [{draft:true},{user:{type:'Bot'}},{head:{repo:{full_name:'fork/Workbench'}}}]){
    assert.equal(eligible({...pr,...change},repo,'admin'),false)
  }
  for(const permission of ['read','triage',undefined])assert.equal(eligible(pr,repo,permission),false)
  for(const change of [
    {state:'closed'},{draft:true},{base:{ref:'next'}},{head:{repo:{full_name:'fork/Workbench'}}},
    {head:{repo:null}},{user:{type:'Bot'}},{author_association:'COLLABORATOR'},{author_association:'NONE'}
  ]){
    assert.equal(eligible({...pr,...change},repo,'write'),false,JSON.stringify(change))
  }
})

test('both required checks must come from GitHub Actions across active rulesets',()=>{
  const ci={context:'PR CI',integration_id:15368}
  const ai={context:'Codex Review',integration_id:15368}
  const rule=(...checks)=>({type:'required_status_checks',parameters:{required_status_checks:checks}})
  assert.equal(protectedMain([rule(ci),rule(ai)]),true)
  assert.equal(protectedMain([rule(ci,ai)]),true)
  for(const rules of [[],[rule(ci)],[rule(ai)],[rule(ci,{...ai,integration_id:1})],
    [rule({...ci,integration_id:null},ai)],[rule(ci),{...rule(ai),type:'pull_request'}]]){
    assert.equal(protectedMain(rules),false)
  }
})

const repo='RMT-and-Her-Friends/Workbench'
const ruleset=JSON.parse(readFileSync(new URL('../../.github/rulesets/codex-review.json',import.meta.url)))
test('only repository admins can bypass the separate AI rule and only through a PR',()=>{
  assert.equal(ruleset.enforcement,'active')
  assert.deepEqual(ruleset.conditions.ref_name,{include:['refs/heads/main'],exclude:[]})
  assert.deepEqual(ruleset.bypass_actors,[{actor_type:'RepositoryRole',actor_id:5,bypass_mode:'pull_request'}])
  assert.equal(ruleset.rules.length,1)
  assert.deepEqual(ruleset.rules[0].parameters.required_status_checks,[{context:'Codex Review',integration_id:15368}])
})

test('refresh reads live pages and publishes only a head status, never a merge request',()=>{
  function run(pages){
    const writes=[]
    refresh((endpoint,body)=>{
      if(endpoint!=='graphql')return writes.push({endpoint,...body})
      assert.ok(body.query.startsWith('query('))
      const {head=sha,nodes}=pages.shift()
      const pageInfo={hasPreviousPage:pages.length>0,startCursor:'older'}
      return {data:{repository:{pullRequest:{state:'OPEN',baseRefName:'main',headRefOid:head,comments:{nodes,pageInfo}}}}}
    },repo,42)
    assert.equal(writes.length,1)
    assert.equal(writes[0].endpoint,'repos/'+repo+'/statuses/'+sha)
    assert.equal(writes[0].context,'Codex Review')
    return writes[0].state
  }
  const fake={...summary(),author:{__typename:'User',login:'somebody'}}
  assert.equal(run([{nodes:[fake]},{nodes:[summary()]}]),'success')
  assert.equal(run([{nodes:[summary(),summary({status:'running'})]}]),'pending')
  assert.equal(run([{nodes:[summary(),summary({has_any_findings:true})]}]),'failure')
  assert.equal(run([{nodes:[fake]}]),'pending')
  assert.throws(()=>run([{nodes:[]},{nodes:[summary()],head:'b'.repeat(40)}]),/提交已变化/)
})

test('only arm native squash for the live head when CI and Codex are enforced',()=>{
  const ci={type:'required_status_checks',parameters:{required_status_checks:[{context:'PR CI',integration_id:15368}]}}
  const pr={state:'open',draft:false,base:{ref:'main'},head:{repo:{full_name:repo},sha},
    user:{type:'User',login:'member'},author_association:'MEMBER'}
  function run(change={},rules=[ci,...ruleset.rules]){
    const calls=[]
    enableAuto(endpoint=>{
      if(endpoint.endsWith('/pulls/42'))return {...pr,...change}
      if(endpoint.endsWith('/collaborators/member/permission'))return {permission:'write'}
      if(endpoint.endsWith('/rules/branches/main'))return rules
      assert.fail(endpoint)
    },repo,42,(command,args)=>calls.push([command,...args]))
    return calls
  }
  assert.deepEqual(run(),[['gh','pr','merge','42','--repo',repo,'--auto','--squash','--match-head-commit',sha]])
  assert.deepEqual(run({draft:true}),[])
  assert.deepEqual(run({auto_merge:{}}),[])
  assert.throws(()=>run({},[ci]),/缺少必需检查/)
})
