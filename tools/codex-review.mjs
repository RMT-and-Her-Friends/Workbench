import {execFileSync} from 'node:child_process'
import {pathToFileURL} from 'node:url'

const context='Codex Review'
const marker='<!-- codex-pull-request-review-summary -->'
const codex=actor=>actor?.__typename==='Bot' && actor.databaseId===199175422 &&
  actor.login==='chatgpt-codex-connector'

export function reviewState(comment,sha){
  if(!comment)return 'pending'
  if(!codex(comment.author)||comment.isMinimized!==false||
    ((comment.lastEditedAt||comment.editor)&&!codex(comment.editor)))return 'failure'
  const [header,line]=comment.body.split(/\r?\n/)
  const match=line?.match(/^<!-- codex-review-state:v1 (.+) -->$/)
  if(header!==marker||!match)return 'failure'
  let review
  try{review=JSON.parse(match[1]).code_review}catch{return 'failure'}
  if(!review)return 'failure'
  if(review.commit_sha!==sha||['queued','running','pending'].includes(review.status))return 'pending'
  return review.status==='completed' && review.has_any_findings===false &&
    review.has_unresolved_findings===false?'success':'failure'
}

function localPR(pr,repo){
  return pr.state==='open' && pr.draft===false && pr.base.ref==='main' &&
    pr.head.repo?.full_name===repo && pr.user.type==='User'
}

export function eligible(pr,repo,permission){
  // Organization membership may not be visible to the workflow token.
  // Repository administration is independently verifiable on the live PR.
  return localPR(pr,repo) && (permission==='admin' ||
    (['OWNER','MEMBER'].includes(pr.author_association)&&['write','maintain'].includes(permission)))
}

export function protectedMain(rules){
  const checks=rules.filter(rule=>rule.type==='required_status_checks')
    .flatMap(rule=>rule.parameters.required_status_checks)
  return ['PR CI',context].every(name=>checks.some(c=>c.context===name&&c.integration_id===15368))
}

const query=`query($owner:String!, $name:String!, $number:Int!, $before:String) {
  repository(owner:$owner,name:$name) {
    pullRequest(number:$number) {
      state baseRefName headRefOid
      comments(last:50,before:$before) {
        pageInfo { hasPreviousPage startCursor }
        nodes {
          author { __typename login ... on Bot { databaseId } }
          editor { __typename login ... on Bot { databaseId } }
          lastEditedAt isMinimized body url
        }
      }
    }
  }
}`

// Read live state even on a replay. An event can be delayed, or belong to main
// (issue_comment), and the PR may have advanced while the runner was queued.
export function latestReview(api,repo,number){
  const [owner,name]=repo.split('/')
  let before=null,sha
  do{
    const {data}=api('graphql',{query,variables:{owner,name,number,before}})
    const pr=data.repository.pullRequest
    if(pr.state!=='OPEN'||pr.baseRefName!=='main')return
    if(sha&&sha!==pr.headRefOid)throw Error('读取审核时提交已变化，请刷新。')
    sha=pr.headRefOid
    const {nodes,pageInfo}=pr.comments
    const summary=nodes.findLast(c=>codex(c.author)&&c.body.startsWith(marker))
    if(summary)return {sha,state:reviewState(summary,sha),url:summary.url}
    before=pageInfo.hasPreviousPage?pageInfo.startCursor:null
  }while(before)
  return {sha,state:'pending'}
}

export function refresh(api,repo,number){
  const result=latestReview(api,repo,number)
  if(!result)return
  const {sha,state,url}=result
  const description={
    success:'Codex 已审核当前提交，未发现问题',
    pending:'等待 Codex 审核当前提交。如未触发，请评论 @codex review',
    failure:'Codex 发现问题或无法核实审核结果，请查看摘要并重新审核'
  }[state]
  // The required status belongs to the PR head, never to the workflow job.
  api('repos/'+repo+'/statuses/'+sha,{
    context,state,description,target_url:url||'https://github.com/'+repo+'/pull/'+number
  })
  console.log(sha,state,description)
}

export function enableAuto(api,repo,number,run){
  const root='repos/'+repo
  const pr=api(root+'/pulls/'+number)
  if(pr.auto_merge||!localPR(pr,repo))return
  const {permission}=api(root+'/collaborators/'+encodeURIComponent(pr.user.login)+'/permission')
  if(!eligible(pr,repo,permission)){
    console.log('保留人工合并，未能确认作者的仓库成员身份和权限。')
    return
  }
  if(!protectedMain(api(root+'/rules/branches/main')))throw Error('main 缺少必需检查，未启用自动合并。')
  // gh also handles a ready-for-review PR whose required checks finished
  // before this job started. The Actions identity has no ruleset bypass.
  run('gh',['pr','merge',String(number),'--repo',repo,'--auto','--squash',
    '--match-head-commit',pr.head.sha],{stdio:'inherit'})
}

function api(endpoint,body){
  const args=['api',endpoint]
  if(body)args.push('--input','-')
  const result=JSON.parse(execFileSync('gh',args,{
    input:JSON.stringify(body),encoding:'utf8',maxBuffer:16*1024*1024,windowsHide:true
  }))
  if(result.errors)throw Error('GitHub API 未返回完整结果。')
  return result
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const repo=process.env.GITHUB_REPOSITORY
  const number=Number(process.env.PR_NUMBER)
  if(!Number.isSafeInteger(number)||number<1)throw Error('无效的 PR 编号。')
  switch(process.argv[2]){
    case 'review':refresh(api,repo,number);break
    case 'auto':enableAuto(api,repo,number,execFileSync);break
    default:throw Error('请选择 review 或 auto。')
  }
}
