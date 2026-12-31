// Flatten only the allowlisted, already verified assets for a private draft.
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
import path from 'node:path'
const draft=process.env.RMT_PRIVATE_DRAFT
assert(draft)
const out='dist/private-draft'
mkdirSync(out)
const hashes=[]
function put(name,bytes){
  assert.match(name,/^[a-zA-Z0-9][\w.+-]*$/)
  writeFileSync(path.join(out,name),bytes,{flag:'wx'})
  hashes.push(createHash('sha256').update(bytes).digest('hex')+'  '+name)
}
for(const [dir,scopes] of [['signed',['workbench','frontend','plugins']],['bootstrap-signed',['workbench']]]){
  for(const scope of scopes){
    const index='rmt-'+scope+'-beta'
    const raw=readFileSync('dist/'+dir+'/'+index+'/index.json')
    const doc=JSON.parse(JSON.parse(raw).payload)
    assert.equal(doc.draft,draft)
    assert(doc.items.length)
    for(const item of doc.items){
      const bytes=readFileSync('dist/'+dir+'/'+item.path)
      assert.equal(createHash('sha256').update(bytes).digest('hex'),item.sha256)
      put(path.basename(item.path),bytes)
    }
    put((dir==='signed'?index:'bootstrap')+'.json',raw)
  }
}
writeFileSync(path.join(out,'SHA256SUMS.txt'),hashes.sort().join('\n')+'\n',{flag:'wx'})
