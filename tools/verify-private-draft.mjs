// Read-only GitHub preflight. Download to an empty directory and compare the
// draft metadata, tag, exact revision and every package digest with SHA256SUMS.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {existsSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
const [tag,commit,dest]=process.argv.slice(2)
assert.match(tag,/^v0\.9\.2-private-signed\.\d+$/)
assert.match(commit,/^[0-9a-f]{40}$/)
const repo='RMT-and-Her-Friends/Workbench'
const gh=(...args)=>execFileSync('gh',args,{encoding:'utf8',maxBuffer:8*1024*1024,timeout:300000,windowsHide:true})
const data=JSON.parse(gh('api','repos/'+repo+'/releases?per_page=100'))
const matching=data.filter(d=>d.tag_name===tag)
assert.equal(matching.length,1)
const [draft]=matching
assert(draft.draft&&draft.prerelease&&!draft.published_at)
assert.equal(draft.target_commitish,commit)
const assets=new Map(draft.assets.map(a=>[a.name,a]))
assert.equal(assets.size,draft.assets.length)
assert(assets.size>6)
for(const a of assets.values()){
  assert.equal(a.state,'uploaded')
  assert.match(a.name,/^[a-zA-Z0-9][\w.+-]*$/)
  assert.match(a.digest,/^sha256:[a-f0-9]{64}$/)
}
assert.equal(JSON.parse(gh('api','repos/'+repo+'/git/matching-refs/tags/'+tag)).length,0)
console.log('PASS unpublished private draft, source and no tag',draft.html_url)
mkdirSync(dest,{recursive:true})
function get(name){
  const file=path.join(dest,name)
  const a=assets.get(name)
  assert(a,name)
  if(!existsSync(file))gh('release','download',tag,'--repo',repo,'--pattern',name,'--dir',dest)
  const bytes=readFileSync(file)
  assert.equal(bytes.length,a.size)
  assert.equal('sha256:'+createHash('sha256').update(bytes).digest('hex'),a.digest)
  console.log('PASS',name,a.size)
  return bytes.toString('utf8')
}
const lines=get('SHA256SUMS.txt').trim().split(/\r?\n/)
const expected=new Set(assets.keys())
expected.delete('SHA256SUMS.txt')
for(const line of lines){
  const [hash,name]=line.split('  ')
  assert(expected.delete(name))
  assert.equal(assets.get(name).digest,'sha256:'+hash)
}
assert.equal(expected.size,0)
console.log('PASS GitHub digests for all',assets.size,'assets')
const receipt={id:draft.id,url:draft.html_url,tag,commit,assets:[...assets.values()].map(({name,size,digest})=>({name,size,digest}))}
writeFileSync(path.join(dest,'receipt.json'),JSON.stringify(receipt,null,2))
const index=JSON.parse(JSON.parse(get('bootstrap.json')).payload)
assert.equal(index.draft,tag)
assert.equal(index.test,false)
assert.equal(index.channel,'beta')
assert.equal(index.scope,'workbench')
const file='rmt-workbench-0.9.1-windows-x64.zip'
assert.equal('sha256:'+index.items[0].sha256,assets.get(file).digest)
get(file)
